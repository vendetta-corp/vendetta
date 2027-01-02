//! The proxies a computer serves for the fleet (docs/dev/coordinator-proxies.md):
//! `shared-logins` and `git-proxy`, each on the one worker that holds its grant
//! ([`holder`]), which has the logins. The coordinator reads none of what they
//! serve.
//!
//! Their targets are each linked worker's own, from that worker's own code:
//! the coordinator asks the worker the plugin's question (`proxy_call`) and
//! gives the holder the answers, each target's id and person wrapped as that
//! worker's ([`wrap`]), as the fleet wraps listings. Reports go back to each
//! worker, its part unwrapped. Nothing here decides who gets what: the
//! worker's sharing store and resolver do.
//!
//! Each target has a folder on the holder ([`fleet_folder`]). The holder says
//! what is in them ([`Told`], `Own::HolderFolders`), which the coordinator
//! keeps and gives each worker its part of ([`Sent`], `Own::ProxyFolders`).
//! Each connection to one of those sockets arrives as a pipe on the worker's
//! link (`Own::Connect`) and is joined to a pipe opened to the holder
//! ([`connect`]).
//!
//! `tools` still runs under the coordinator, and is answered here ([`answer`]).

use super::serve::Coordinator;
use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use vendetta_base::link::wire::{File, Folder};
use vendetta_protocol::{
    Welcome,
    rpc::coordinator::{Lease, Proxies},
};

pub const CLAUDE: &str = "shared-logins";
pub const GIT: &str = "git-proxy";
pub const TOOLS: &str = "tools";
/// The plugins one worker serves for the fleet, each named by its grant's job.
pub const HELD: [&str; 2] = [CLAUDE, GIT];
use vendetta_base::proxies::HOST;

/// How often a proxy plugin hears that the workers or their targets changed.
pub(super) const WATCH: Duration = Duration::from_millis(500);
/// How long a worker has to answer one of its proxies' questions.
const CALL: Duration = Duration::from_secs(10);
/// A gitconfig's size, at most.
const MAX_FOLDER_BYTES: u64 = 16 * 1024 * 1024;
/// The files one line of folders carries, at most; the rest follow.
const LINE_BYTES: u64 = 24 * 1024 * 1024;
/// The most folders one holder keeps.
const MAX_FOLDERS: usize = 4096;

/// Whether `coordinator.toml` runs the tools plugin: by default it does.
pub fn tools_offered(plugins: &toml::Table) -> bool {
    plugins
        .get(TOOLS)
        .is_none_or(|table| table.get("enabled").and_then(toml::Value::as_bool) != Some(false))
}

/// Whether `plugin` is the tools plugin of the coordinator's, which has no
/// targets of its own and offers its gateway to the fleet (`super::tools`).
pub(crate) fn is_proxy(plugin: &str) -> bool {
    plugin == TOOLS
}

/// A socket of a target's folder: the Claude proxy's or the git proxy's.
/// What is shared besides is each worker's own tools plugin's.
pub fn valid_socket(name: &str) -> bool {
    matches!(name, "claude.sock" | "codex.sock" | "agy.sock" | "git.sock")
}

/// A file of a target's folder: the git proxy's `gitconfig`.
pub fn valid_file(path: &str) -> bool {
    path == "gitconfig"
}

/// Whether a folder's entry is the git proxy's, else the Claude proxy's.
pub fn is_git(name: &str) -> bool {
    matches!(name, "git.sock" | "gitconfig")
}

/// The plugin that serves the folder's entry `name`.
pub fn plugin_of(name: &str) -> &'static str {
    if is_git(name) { GIT } else { CLAUDE }
}

// Ids, people, and folders, wrapped as their worker's.

/// A worker's target id as the plugins see it: `worker:ID` for its host,
/// `worker:ID/INNER` for the rest.
fn wrap_id(worker: &str, id: &str) -> String {
    if id == HOST {
        format!("worker:{worker}")
    } else {
        format!("worker:{worker}/{id}")
    }
}

/// The worker and its own name of a wrapped id or person.
fn unwrap(wrapped: &str) -> Option<(&str, Option<&str>)> {
    let rest = wrapped.strip_prefix("worker:")?;
    match rest.split_once('/') {
        Some((worker, inner)) => Some((worker, Some(inner))),
        None => Some((rest, None)),
    }
}

/// A target's person as the plugins see it: its worker's admin
/// (`worker:ID`), or a person of that worker (`worker:ID/NAME`). Each is
/// limited on its own.
fn wrap_person(worker: &str, person: Option<&str>) -> String {
    match person {
        Some(person) => format!("worker:{worker}/{person}"),
        None => format!("worker:{worker}"),
    }
}

/// The holder's folder for the wrapped target `id`, `p/KEY` under its
/// `state`: short, since a socket's path is at most 107 bytes.
pub fn fleet_folder(state: &Path, id: &str) -> PathBuf {
    let key = vendetta_protocol::reference::key_hash(id);
    state.join("p").join(&key[..12])
}

/// A worker's target as the holder sees it, its folder the holder's to name.
fn wrap(worker: &str, mut target: Value) -> Option<Value> {
    let id = target["id"].as_str()?.to_owned();
    target["id"] = json!(wrap_id(worker, &id));
    target["instance"] = json!(wrap_person(worker, target["instance"].as_str()));
    target.as_object_mut()?.remove("dir");
    Some(target)
}

/// A report's target as its worker has it, if it is `worker`'s.
fn unwrap_target(worker: &str, target: &Value) -> Option<Value> {
    let (of, inner) = unwrap(target["id"].as_str()?)?;
    if of != worker {
        return None;
    }
    let mut target = target.clone();
    target["id"] = json!(inner.unwrap_or(HOST));
    target["instance"] = match target["instance"].as_str().and_then(unwrap) {
        Some((_, Some(person))) => json!(person),
        _ => Value::Null,
    };
    Some(target)
}

// What the coordinator keeps of its workers' targets.

/// Each worker's targets, as it last answered, and the plugins' last
/// reports, which a worker linking later is told.
#[derive(Default)]
pub struct Targets {
    known: Mutex<HashMap<String, Known>>,
    /// Raised when a worker's targets may have changed.
    version: AtomicU64,
    reports: Mutex<BTreeMap<&'static str, Value>>,
}

#[derive(Clone, Default)]
struct Known {
    claude: Vec<Value>,
    git: Vec<Value>,
    /// Which proxy's targets it answered, Claude's and git's, or a
    /// handover carried: until then none of them is ruled out.
    asked: (bool, bool),
}

impl Known {
    fn of(&mut self, plugin: &str) -> &mut Vec<Value> {
        if plugin == CLAUDE {
            &mut self.claude
        } else {
            &mut self.git
        }
    }

    /// `plugin`'s targets, as the worker answered them.
    fn answered(&mut self, plugin: &str, targets: Vec<Value>) {
        *self.of(plugin) = targets;
        if plugin == CLAUDE {
            self.asked.0 = true;
        } else {
            self.asked.1 = true;
        }
    }
}

impl Targets {
    /// A worker linked or left, or said its targets changed.
    pub fn changed(&self) {
        self.version.fetch_add(1, Ordering::AcqRel);
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// Whether worker `worker`'s pipe may join its target `id`: one it
    /// answered, or any while that proxy's targets were not asked of it yet
    /// (a coordinator just started), as its proxy binds a socket only for
    /// the worker's own targets, in the worker's own folders.
    fn may_join(&self, worker: &str, git: bool, id: &str) -> bool {
        let known = self.known.lock().unwrap();
        known.get(worker).is_none_or(|known| {
            let (asked, targets) = if git {
                (known.asked.1, &known.git)
            } else {
                (known.asked.0, &known.claude)
            };
            !asked || targets.iter().any(|target| target["id"] == id)
        })
    }

    pub(super) fn export_known(&self) -> HashMap<String, (Vec<Value>, Vec<Value>)> {
        self.known
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), (v.claude.clone(), v.git.clone())))
            .collect()
    }

    pub(super) fn import_known(&self, map: HashMap<String, (Vec<Value>, Vec<Value>)>) {
        if map.is_empty() {
            return;
        }
        let mut known = self.known.lock().unwrap();
        for (worker, (claude, git)) in map {
            known.entry(worker).or_insert_with(|| Known {
                claude,
                git,
                asked: (true, true),
            });
        }
        self.changed();
    }
}

// The holder.

/// The grant of `plugin`, held or not linked; none while no worker asked.
fn grant(coordinator: &Coordinator, plugin: &str) -> Option<Lease> {
    let grant = coordinator.leases.holder(plugin).ok()?;
    (!grant.holder.is_empty()).then_some(grant)
}

/// The linked worker that holds `plugin` now, and its link: one of the
/// owner's own.
pub(super) fn holder(
    coordinator: &Coordinator,
    plugin: &str,
) -> Option<(Lease, Arc<super::link::Link>)> {
    let grant = grant(coordinator, plugin)?;
    if !coordinator.registry.is_owner_worker(&grant.holder) {
        return None;
    }
    let link = coordinator.router.linked(&grant.holder)?;
    Some((grant, link))
}

/// What worker `id` is offered: what has a holder, its git hosts as that
/// holder said, and which of the holders are not linked now.
pub(super) fn offered(coordinator: &Coordinator, id: &str) -> Proxies {
    let claude = grant(coordinator, CLAUDE).is_some();
    let git = match grant(coordinator, GIT) {
        Some(_) => coordinator.relay.hosts(),
        None => Vec::new(),
    };
    let proxies = Proxies {
        claude,
        git,
        tools: coordinator.tools,
        away: Vec::new(),
    };
    let mut proxies = of(&proxies, &coordinator.registry, id);
    proxies.away = HELD
        .into_iter()
        .filter(|plugin| match *plugin {
            CLAUDE => proxies.claude,
            _ => !proxies.git.is_empty(),
        })
        .filter(|plugin| holder(coordinator, plugin).is_none())
        .map(str::to_owned)
        .collect();
    proxies
}

/// Worker `id`'s pipe `s` on `link` to `socket` of its own target `target`,
/// never another's or a path it names: joined to one opened to the holder,
/// which hears which worker asks from here. A worker that relinks to a
/// coordinator just started connects at once, so its targets may not be known
/// yet; the holder's socket is then waited for there.
pub(super) fn connect(
    coordinator: &Coordinator,
    id: &str,
    link: &Arc<super::link::Link>,
    s: u32,
    pipe_id: Option<String>,
    target: &str,
    socket: &str,
) {
    let git = is_git(socket);
    let proxies = offered(coordinator, id);
    let offers = if git {
        !proxies.git.is_empty()
    } else {
        proxies.claude
    };
    // A coordinator's own pipes are told by their wrapped targets.
    if !valid_socket(socket)
        || !offers
        || target.starts_with("worker:")
        || !vendetta_protocol::rpc::coordinator::valid_worker_id(id)
        || !coordinator.proxy_targets.may_join(id, git, target)
    {
        return link.refuse_pipe(s, "No such socket");
    }
    let Some((_, holder)) = holder(coordinator, plugin_of(socket)) else {
        return link.refuse_pipe(s, "The computer that serves it is not linked");
    };
    let opened = UnixStream::pair()
        .map_err(anyhow::Error::from)
        .and_then(|(near, far)| {
            holder
                .try_open_pipe(&wrap_id(id, target), socket, far)
                .map_err(|(_, error)| error)?;
            Ok(near)
        });
    match opened {
        Ok(near) => link.join_pipe_stream(s, pipe_id, target, socket, near),
        Err(error) => link.refuse_pipe(s, &format!("{error:#}")),
    }
}

/// Whether the suspended pipe to `target` is one the coordinator opened, to
/// the holder.
pub(super) fn opened_here(target: &str) -> bool {
    target.starts_with("worker:")
}

/// The holder's `fleet_proxy {method, epoch}` on its link, as worker `id`:
/// `proxy_targets` or `git_targets` (with `hosts`), answering every worker's
/// targets, and `proxy_report` or `git_report`, told each worker. Only the
/// holder at its grant's `epoch` is answered, by the link's identity.
pub(super) fn holder_call(coordinator: &Coordinator, id: &str, params: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Call {
        method: String,
        epoch: u64,
        #[serde(default)]
        params: Value,
        #[serde(default)]
        hosts: Vec<String>,
    }
    let call: Call = serde_json::from_value(params).context("fleet_proxy")?;
    let (method, plugin) = match call.method.as_str() {
        "proxy_targets" => ("proxy_targets", CLAUDE),
        "proxy_report" => ("proxy_report", CLAUDE),
        "git_targets" => ("git_targets", GIT),
        "git_report" => ("git_report", GIT),
        method => bail!("fleet_proxy: {method} is no proxy's"),
    };
    coordinator.leases.fence(plugin, id, call.epoch)?;
    Ok(match method {
        "proxy_report" | "git_report" => {
            report(coordinator, method, call.params);
            json!({})
        }
        "git_targets" => {
            coordinator.relay.set_hosts(call.hosts);
            targets(coordinator, plugin)
        }
        _ => targets(coordinator, plugin),
    })
}

/// The holder's folders of `plugin`, whole, on its link as worker `id`.
pub(super) fn holder_folders(
    coordinator: &Coordinator,
    id: &str,
    plugin: &str,
    epoch: u64,
    folders: Vec<Folder>,
) -> Result<()> {
    ensure!(HELD.contains(&plugin), "{plugin} is no proxy");
    coordinator.leases.fence(plugin, id, epoch)?;
    coordinator.relay.take(id, plugin, epoch, folders);
    Ok(())
}

// What the holders keep in their folders.

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Words {
    /// The git proxy's hosts, as its holder said.
    #[serde(default)]
    hosts: Vec<String>,
    /// Each plugin's folders, by wrapped target.
    #[serde(default)]
    plugins: BTreeMap<String, Word>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Word {
    holder: String,
    epoch: u64,
    folders: BTreeMap<String, Kept>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    sockets: Vec<String>,
    files: Vec<File>,
    /// Raised when the files change.
    #[serde(skip)]
    revision: u64,
}

/// The holders' last word on their folders, and the git hosts, kept across
/// restarts: a worker that links later, or while a holder is away, is told
/// the same.
pub struct Relay {
    path: PathBuf,
    words: Mutex<Words>,
    version: AtomicU64,
}

impl Relay {
    pub fn open(path: PathBuf) -> Result<Self> {
        let words = vendetta_protocol_rt::load_json::<Words>(&path, super::MAX_STATE)?;
        Ok(Self {
            path,
            words: Mutex::new(words),
            version: AtomicU64::new(1),
        })
    }

    fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn hosts(&self) -> Vec<String> {
        self.words.lock().unwrap().hosts.clone()
    }

    fn changed(&self, words: &Words) {
        self.version.fetch_add(1, Ordering::AcqRel);
        let written = serde_json::to_vec(words)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| vendetta_protocol_rt::write_private(&self.path, &bytes));
        if let Err(error) = written {
            eprintln!("Coordinator proxies: keeping their folders: {error:#}");
        }
    }

    fn set_hosts(&self, hosts: Vec<String>) {
        let mut words = self.words.lock().unwrap();
        if words.hosts != hosts {
            words.hosts = hosts;
            self.changed(&words);
        }
    }

    /// `holder`'s folders of `plugin` at `epoch`: only its own entries, and a
    /// folder's files stay where it says nothing of them.
    fn take(&self, holder: &str, plugin: &str, epoch: u64, folders: Vec<Folder>) {
        let mut words = self.words.lock().unwrap();
        let revision = self.version() + 1;
        let before = words.plugins.remove(plugin).unwrap_or_default();
        let same = before.holder == holder && before.epoch == epoch;
        let mut next = Word {
            holder: holder.to_owned(),
            epoch,
            folders: BTreeMap::new(),
        };
        for folder in folders.into_iter().take(MAX_FOLDERS) {
            if unwrap(&folder.target).is_none() {
                continue;
            }
            let mut kept = before
                .folders
                .get(&folder.target)
                .filter(|_| same)
                .cloned()
                .unwrap_or_default();
            kept.sockets = folder
                .sockets
                .into_iter()
                .filter(|name| valid_socket(name) && plugin_of(name) == plugin)
                .collect();
            if let Some(mut files) = folder.files {
                files.retain(|file| {
                    plugin == GIT
                        && valid_file(&file.path)
                        && file.link.is_none()
                        && (file.data.as_ref())
                            .is_none_or(|data| data.len() as u64 <= MAX_FOLDER_BYTES * 2)
                });
                files.truncate(1);
                if kept.files != files || kept.revision == 0 {
                    (kept.files, kept.revision) = (files, revision);
                }
            }
            next.folders.insert(folder.target, kept);
        }
        let unchanged = same && next.folders == before.folders;
        words.plugins.insert(plugin.to_owned(), next);
        if !unchanged {
            self.changed(&words);
        }
    }
}

/// What one link last told its worker of the holders' folders.
#[derive(Default)]
pub struct Sent {
    version: u64,
    granted: [bool; 2],
    told: BTreeMap<String, Vec<String>>,
    files: BTreeMap<String, u64>,
}

impl Sent {
    /// The `proxy_folders` line for worker `id`, when its part changed since
    /// this link last told it. Nothing until it has a part, so a coordinator
    /// just started never tells it it has none.
    pub(super) fn next(&mut self, coordinator: &Coordinator, id: &str) -> Option<super::Own> {
        let proxies = offered(coordinator, id);
        let granted = [proxies.claude, !proxies.git.is_empty()];
        let version = coordinator.relay.version();
        if version == self.version && granted == self.granted {
            return None;
        }
        let (folders, whole) = self.part(&coordinator.relay, id, granted);
        // What did not fit one line is looked at again.
        (self.version, self.granted) = (if whole { version } else { 0 }, granted);
        folders.map(|folders| super::Own::ProxyFolders { folders })
    }

    /// Worker `id`'s part of the words, if new; and whether all of it fit.
    fn part(&mut self, relay: &Relay, id: &str, granted: [bool; 2]) -> (Option<Vec<Folder>>, bool) {
        let words = relay.words.lock().unwrap();
        let mut folders = BTreeMap::<String, Folder>::new();
        let mut files = BTreeMap::new();
        let mut budget = LINE_BYTES;
        let (mut new_files, mut whole) = (false, true);
        for (plugin, offered) in HELD.into_iter().zip(granted) {
            let Some(word) = words.plugins.get(plugin).filter(|_| offered) else {
                continue;
            };
            for (wrapped, kept) in &word.folders {
                let Some((worker, inner)) = unwrap(wrapped) else {
                    continue;
                };
                if worker != id {
                    continue;
                }
                let target = inner.unwrap_or(HOST).to_owned();
                let folder = folders.entry(target.clone()).or_insert_with(|| Folder {
                    target: target.clone(),
                    sockets: Vec::new(),
                    files: None,
                });
                folder.sockets.extend(kept.sockets.iter().cloned());
                if plugin != GIT || kept.revision == 0 && kept.files.is_empty() {
                    continue;
                }
                // Read back after a restart, revision 0 is told once all the same.
                let revision = kept.revision + 1;
                if self.files.get(&target) == Some(&revision) {
                    files.insert(target, revision);
                    continue;
                }
                let size: u64 = (kept.files.iter())
                    .filter_map(|file| file.data.as_ref())
                    .map(|data| data.len() as u64)
                    .sum();
                if size > budget {
                    whole = false;
                    continue;
                }
                budget -= size;
                folder.files = Some(kept.files.clone());
                files.insert(target, revision);
                new_files = true;
            }
        }
        let told: BTreeMap<String, Vec<String>> = folders
            .iter()
            .map(|(target, folder)| (target.clone(), folder.sockets.clone()))
            .collect();
        if told == self.told && !new_files {
            return (None, whole);
        }
        (self.told, self.files) = (told, files);
        (Some(folders.into_values().collect()), whole)
    }
}

// Asking a worker.

/// One of the plugin's questions, asked of worker `link`, which answers it
/// with its own code as its own proxy plugin's.
fn ask(link: &Arc<super::link::Link>, method: &str, params: Value) -> Result<Value> {
    link.lease()?.call(
        "proxy_call",
        json!({"method": method, "params": params}),
        CALL,
    )
}

/// `method` asked of every linked worker at once.
fn ask_all(
    coordinator: &Coordinator,
    method: &str,
    params: &Value,
) -> Vec<(String, Result<Value>)> {
    let linked = coordinator.router.all();
    thread::scope(|scope| {
        let asked: Vec<_> = linked
            .iter()
            .map(|(id, _, link)| {
                vendetta_instance::scoped(scope, move || {
                    (id.clone(), ask(link, method, params.clone()))
                })
            })
            .collect();
        asked
            .into_iter()
            .filter_map(|asked| asked.join().ok())
            .collect()
    })
}

/// Tells worker `id` its part of a report, on a thread of its own: the
/// plugin never waits on a worker.
fn tell(coordinator: &Coordinator, id: &str, method: &'static str, part: Value) {
    let Some(link) = coordinator.router.linked(id) else {
        return;
    };
    let id = id.to_owned();
    let spawned = vendetta_instance::Builder::new()
        .name("proxy report".into())
        .spawn(move || {
            if let Err(error) = ask(&link, method, part) {
                eprintln!("Coordinator proxies: {method} to worker {id}: {error:#}");
            }
        });
    if let Err(error) = spawned {
        eprintln!("Coordinator proxies: {method}: {error}");
    }
}

/// Every linked worker's targets for `plugin`, wrapped. A worker that does
/// not answer keeps those it gave last; a worker removed has none.
fn targets(coordinator: &Coordinator, plugin: &str) -> Value {
    let method = if plugin == CLAUDE {
        "proxy_targets"
    } else {
        "git_targets"
    };
    let answers = ask_all(coordinator, method, &json!({}));
    let enrolled: BTreeSet<String> = coordinator
        .registry
        .list()
        .into_iter()
        .map(|worker| worker.id)
        .collect();
    let mut known = coordinator.proxy_targets.known.lock().unwrap();
    for (id, answer) in answers {
        // A run is offered no git (`of`).
        if plugin == GIT && coordinator.registry.is_run(&id) {
            continue;
        }
        match answer {
            Ok(answer) => {
                known.entry(id).or_default().answered(
                    plugin,
                    answer["targets"].as_array().cloned().unwrap_or_default(),
                );
            }
            Err(error) => eprintln!("Coordinator proxies: {method} of worker {id}: {error:#}"),
        }
    }
    known.retain(|id, _| enrolled.contains(id));
    let mut wrapped = Vec::new();
    for (id, of) in known.iter_mut() {
        wrapped.extend(
            of.of(plugin)
                .iter()
                .cloned()
                .filter_map(|target| wrap(id, target)),
        );
    }
    json!({ "targets": wrapped })
}

/// A report's part for worker `id`: its targets unwrapped, and the source
/// whole for the owner's own; one made for a person is not told the login's limits, nor its account.
fn part(report: &Value, id: &str, owners: bool) -> Value {
    let targets: Vec<Value> = report["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|target| unwrap_target(id, target))
        .collect();
    let mut source = report["source"].clone();
    if !owners && let Some(source) = source.as_object_mut() {
        for owners_alone in ["limits", "account", "organization", "email"] {
            source.remove(owners_alone);
        }
    }
    json!({"source": source, "targets": targets})
}

/// A report passed to each worker, kept for those linking later.
fn report(coordinator: &Coordinator, method: &'static str, params: Value) {
    coordinator
        .proxy_targets
        .reports
        .lock()
        .unwrap()
        .insert(method, params.clone());
    for (id, _, _) in coordinator.router.all() {
        tell(
            coordinator,
            &id,
            method,
            report_part(coordinator, method, &params, &id),
        );
    }
}

fn report_part(coordinator: &Coordinator, method: &str, report: &Value, id: &str) -> Value {
    match method {
        "proxy_report" | "git_report" => part(report, id, coordinator.registry.is_owner_worker(id)),
        _ => report.clone(),
    }
}

/// A worker just linked: its targets are asked again, and it hears the
/// plugins' last reports.
pub fn linked(coordinator: &Coordinator, id: &str) {
    coordinator.proxy_targets.changed();
    // A Master that linked after the plugins declared hears their references.
    super::plugins::announce_all(coordinator);
    super::approvals::announce(coordinator);
    let reports = coordinator.proxy_targets.reports.lock().unwrap().clone();
    for (method, report) in reports {
        let plugin = if method == "git_report" { GIT } else { CLAUDE };
        if grant(coordinator, plugin).is_none() {
            continue;
        }
        tell(
            coordinator,
            id,
            method,
            report_part(coordinator, method, &report, id),
        );
    }
}

/// The admin's people as the Master's worker has them, else the first
/// linked worker of the owner's own: the plugin names the admin by them.
fn people(coordinator: &Coordinator) -> Value {
    let master = coordinator.master.resolve(&coordinator.registry);
    let mut linked = coordinator.router.all();
    linked.retain(|(id, _, _)| coordinator.registry.is_owner_worker(id));
    linked.sort_by_key(|(id, _, _)| master.as_ref().is_none_or(|master| &master.id != id));
    linked
        .first()
        .and_then(|(_, _, link)| ask(link, "people", json!({})).ok())
        .unwrap_or_else(|| json!({"people": []}))
}

/// The coordinator's tools plugin's calls.
pub(super) fn answer(
    coordinator: &Coordinator,
    plugin: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    Ok(match method {
        "hello" => serde_json::to_value(Welcome {
            protocol: vendetta_protocol::PROTOCOL,
            tmux_socket: Default::default(),
            build: coordinator.registry.build().clone(),
        })?,
        "people" => people(coordinator),
        // Items of its own in a provider, and the references it reads.
        method if vendetta_secrets::plugin_api::serves(method) => {
            super::plugin_secrets::serve(coordinator, plugin, method, params)?
        }
        vendetta_protocol::secrets::SECRET_CONFIG => {
            super::plugins::secret_config(coordinator, plugin, params)?
        }
        // The coordinator's gateway serves the fleet only: no targets here.
        "tools_targets" => json!({"targets": []}),
        "tools_report" | "share_items_report" => json!({}),
        // Its own pages: each worker shows its part of the reports.
        "subscribe" | "report_health" | "ui_set_page" | "ui_set_contributions" => json!({}),
        _ => bail!("{method} is not served to a coordinator's {plugin}"),
    })
}

/// What the proxies watch: the enrolled workers, and their targets' version.
pub(super) fn watched(coordinator: &Coordinator) -> (BTreeSet<String>, u64) {
    let enrolled = coordinator
        .registry
        .list()
        .into_iter()
        .map(|worker| worker.id)
        .collect();
    (enrolled, coordinator.proxy_targets.version())
}

// The holder's folders, as it reads them.

/// A folder as it is now: its sockets, and a stamp of its files.
struct Scanned {
    sockets: Vec<String>,
    stamp: String,
}

fn scan(dir: &Path) -> Scanned {
    let mut sockets: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|kind| kind.is_socket() && !kind.is_symlink())
        })
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| valid_socket(name))
        .collect();
    sockets.sort();
    let stamp = std::fs::symlink_metadata(dir.join("gitconfig"))
        .ok()
        .filter(std::fs::Metadata::is_file)
        .map(|metadata| {
            format!(
                "gitconfig\0{}\0{}\0{}\0{}\n",
                metadata.mode(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec()
            )
        })
        .unwrap_or_default();
    Scanned { sockets, stamp }
}

/// A folder's files, read: the git proxy's `gitconfig`.
fn read(dir: &Path) -> Result<Vec<File>> {
    let path = dir.join("gitconfig");
    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
        return Ok(Vec::new());
    };
    if !metadata.is_file() {
        return Ok(Vec::new());
    }
    anyhow::ensure!(
        metadata.len() <= MAX_FOLDER_BYTES,
        "{} holds more than {} MiB",
        path.display(),
        MAX_FOLDER_BYTES >> 20
    );
    let bytes = std::fs::read(&path).with_context(|| format!("Read {}", path.display()))?;
    Ok(vec![File {
        path: "gitconfig".into(),
        mode: metadata.mode() & 0o777,
        data: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
        link: None,
    }])
}

/// What one link of the holder's last told the coordinator of its folders.
#[derive(Default)]
pub struct Told {
    folders: BTreeMap<String, (Vec<String>, String)>,
    first: bool,
    /// Why a target's files could not be read, said once.
    unread: BTreeMap<String, String>,
}

impl Told {
    /// What of `targets`, each with its folder here, is new to the worker: a
    /// file that could not be read is told at the pass that can.
    pub fn tell(
        &mut self,
        id: &str,
        targets: impl Iterator<Item = (String, PathBuf)>,
    ) -> Option<Vec<Folder>> {
        let mut now = BTreeMap::new();
        let mut dirs = BTreeMap::new();
        for (target, dir) in targets {
            let scanned = scan(&dir);
            now.insert(target.clone(), (scanned.sockets, scanned.stamp));
            dirs.insert(target, dir);
        }
        if self.first && now == self.folders {
            return None;
        }
        self.unread.retain(|target, _| now.contains_key(target));
        let mut budget = LINE_BYTES;
        let mut folders = Vec::new();
        let mut told = BTreeMap::new();
        for (target, (sockets, stamp)) in now {
            let before = self.folders.get(&target);
            let dir = &dirs[&target];
            let mut files = None;
            let mut kept = stamp.clone();
            // A folder the proxies have not made yet leaves the worker's files as they are.
            let made = dir.is_dir();
            if !made {
                kept = before.map(|(_, before)| before.clone()).unwrap_or_default();
            } else if before.is_none_or(|(_, before)| *before != stamp) {
                let size: u64 = stamp
                    .lines()
                    .filter_map(|line| line.split('\0').nth(2)?.parse::<u64>().ok())
                    .sum();
                if size <= budget {
                    match read(dir) {
                        Ok(read) => {
                            budget -= size;
                            files = Some(read);
                            self.unread.remove(&target);
                        }
                        Err(error) => {
                            kept = before.map(|(_, before)| before.clone()).unwrap_or_default();
                            let why = format!("{error:#}");
                            if self.unread.get(&target) != Some(&why) {
                                eprintln!("Coordinator proxies: {target} of {id}: {why}");
                                self.unread.insert(target.clone(), why);
                            }
                        }
                    }
                } else {
                    // Told at a later pass, with the next line's budget.
                    kept = before.map(|(_, before)| before.clone()).unwrap_or_default();
                }
            }
            told.insert(target.clone(), (sockets.clone(), kept));
            folders.push(Folder {
                target,
                sockets,
                files,
            });
        }
        // Only what could not be told yet differs: nothing to say.
        if self.first && told == self.folders {
            return None;
        }
        self.first = true;
        self.folders = told;
        Some(folders)
    }
}

/// Those of `proxies` worker `id` is offered. Git's reaches every repository
/// of its login: never a run's.
pub(super) fn of(proxies: &Proxies, registry: &super::registry::Registry, id: &str) -> Proxies {
    let mut proxies = proxies.clone();
    if registry.is_run(id) {
        proxies.git.clear();
    }
    proxies
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_runs_unless_it_is_turned_off() {
        assert!(tools_offered(&toml::Table::new()));
        let off: toml::Table = toml::from_str("[tools]\nenabled = false\n").unwrap();
        assert!(!tools_offered(&off));
    }

    #[test]
    fn a_holders_word_keeps_only_its_own_entries_and_files_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("words.json");
        let relay = Relay::open(path.clone()).unwrap();
        let config = File {
            path: "gitconfig".into(),
            mode: 0o600,
            data: Some("eA==".into()),
            link: None,
        };
        let folder = |target: &str, files| Folder {
            target: target.into(),
            sockets: vec!["git.sock".into(), "claude.sock".into(), "../x".into()],
            files,
        };
        let sent = vec![
            folder("worker:a", Some(vec![config.clone()])),
            // Not a wrapped target: nobody's.
            folder("host", None),
        ];
        relay.take("h", GIT, 1, sent);
        let version = relay.version();
        relay.take("h", GIT, 1, vec![folder("worker:a", None)]);
        assert_eq!(relay.version(), version, "unchanged");
        relay.take(
            "h",
            CLAUDE,
            1,
            vec![folder("worker:a", Some(vec![config.clone()]))],
        );
        let again = Relay::open(path).unwrap();
        let words = again.words.lock().unwrap();
        let git = &words.plugins[GIT].folders["worker:a"];
        assert_eq!(
            (git.sockets.as_slice(), git.files.len()),
            (&["git.sock".to_owned()][..], 1)
        );
        assert_eq!(words.plugins[GIT].folders.len(), 1);
        let claude = &words.plugins[CLAUDE].folders["worker:a"];
        assert_eq!(
            (claude.sockets.as_slice(), claude.files.len()),
            (&["claude.sock".to_owned()][..], 0)
        );
        drop(words);
        // Another holder's word replaces it whole.
        again.take("i", GIT, 2, vec![folder("worker:a", None)]);
        assert!(
            again.words.lock().unwrap().plugins[GIT].folders["worker:a"]
                .files
                .is_empty()
        );
    }

    #[test]
    fn a_workers_targets_are_wrapped_as_its_and_reports_unwrapped_for_it_alone() {
        let id = "00112233aabbccdd";
        let host = wrap(
            id,
            json!({"id": "host", "instance": null, "kind": "worker"}),
        )
        .unwrap();
        assert_eq!(host["id"], "worker:00112233aabbccdd");
        assert_eq!(host["instance"], "worker:00112233aabbccdd");
        assert!(host.get("dir").is_none(), "the holder names its folder");
        let theirs = wrap(
            id,
            json!({"id": "instance:ana/sandbox:shop", "instance": "ana", "dir": "/w/x"}),
        )
        .unwrap();
        assert_eq!(
            theirs["id"],
            "worker:00112233aabbccdd/instance:ana/sandbox:shop"
        );
        assert_eq!(theirs["instance"], "worker:00112233aabbccdd/ana");
        assert!(theirs.get("dir").is_none());
        // Short, for its sockets' paths.
        let state = Path::new("/s");
        let folder = fleet_folder(state, theirs["id"].as_str().unwrap());
        assert_ne!(folder, fleet_folder(state, host["id"].as_str().unwrap()));
        assert_eq!(folder.file_name().unwrap().len(), 12);
        let limits = json!([{"name": "weekly", "used_percent": 7.0}]);
        let source = json!({"present": true, "limits": limits, "account": "a",
            "organization": "b", "email": "c"});
        let report = json!({"source": source, "targets": [
            {"id": host["id"], "instance": host["instance"], "requests": 1},
            {"id": theirs["id"], "instance": theirs["instance"], "requests": 2},
            {"id": "worker:ffffffffffffffff/sandbox:lab", "instance": "worker:ffffffffffffffff"},
        ]});
        assert_eq!(
            part(&report, id, true),
            json!({"source": source, "targets": [
                {"id": "host", "instance": null, "requests": 1},
                {"id": "instance:ana/sandbox:shop", "instance": "ana", "requests": 2},
            ]})
        );
        // One made for a person hears that there is a login, not how much of it is used.
        assert_eq!(part(&report, id, false)["source"], json!({"present": true}));
    }

    #[test]
    fn a_pipe_joins_any_own_target_until_its_proxy_asked_then_only_those_answered() {
        let (worker, other) = ("00112233aabbccdd", "ffffffffffffffff");
        let targets = Targets::default();
        // A coordinator just started: nothing asked yet rules out none.
        assert!(targets.may_join(worker, false, "host"));
        targets
            .known
            .lock()
            .unwrap()
            .entry(worker.to_owned())
            .or_default()
            .answered(CLAUDE, vec![json!({"id": "host"})]);
        assert!(targets.may_join(worker, false, "host"));
        assert!(!targets.may_join(worker, false, "sandbox:lab"));
        // Git's were not asked of it, nor anything of another worker.
        assert!(targets.may_join(worker, true, "sandbox:lab"));
        assert!(targets.may_join(other, false, "sandbox:lab"));
        // A handover carries its predecessor's answers whole.
        targets.import_known(HashMap::from([(
            other.to_owned(),
            (vec![json!({"id": "host"})], Vec::new()),
        )]));
        assert!(targets.may_join(other, false, "host"));
        assert!(!targets.may_join(other, false, "sandbox:lab"));
        assert!(!targets.may_join(other, true, "host"));
    }

    #[test]
    fn a_folder_holds_only_proxy_sockets_and_the_gitconfig() {
        for good in ["claude.sock", "git.sock"] {
            assert!(valid_socket(good), "{good}");
        }
        for bad in ["x.sock", "shared/mcp/0123abcd.sock", "/claude.sock"] {
            assert!(!valid_socket(bad), "{bad}");
        }
        assert!(valid_file("gitconfig"));
        for bad in ["shared/plugin/.mcp.json", "x", "/etc/passwd"] {
            assert!(!valid_file(bad), "{bad}");
        }
        assert!(is_git("git.sock") && is_git("gitconfig") && !is_git("claude.sock"));
    }

    #[test]
    fn a_scan_finds_the_sockets_and_reads_the_gitconfig() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("shared/mcp")).unwrap();
        let _a = std::os::unix::net::UnixListener::bind(root.join("claude.sock")).unwrap();
        let _b = std::os::unix::net::UnixListener::bind(root.join("shared/mcp/abc.sock")).unwrap();
        std::fs::write(root.join("gitconfig"), "[x]\n").unwrap();
        let scanned = scan(root);
        assert_eq!(scanned.sockets, ["claude.sock"]);
        let files = read(root).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].data.as_deref(), Some("W3hdCg=="));
        // Unchanged, the same stamp; a file changed, another.
        assert_eq!(scan(root).stamp, scanned.stamp);
        std::fs::write(root.join("gitconfig"), "[y]\nmore\n").unwrap();
        assert_ne!(scan(root).stamp, scanned.stamp);
    }
    #[test]
    fn a_file_that_cannot_be_read_is_not_told_and_said_no_second_time() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("gitconfig");
        std::fs::write(&config, "[x]\n").unwrap();
        let mut told = Told::default();
        let tell =
            |told: &mut Told| told.tell("w", [("a".to_owned(), dir.path().to_owned())].into_iter());
        assert!(tell(&mut told).unwrap()[0].files.is_some());
        let stamp = told.folders["a"].1.clone();
        assert!(tell(&mut told).is_none());

        // Over the limit, it always fails: unread, so not taken as told, and
        // no line comes of it.
        let file = std::fs::File::create(&config).unwrap();
        file.set_len(MAX_FOLDER_BYTES + 1).unwrap();
        assert!(tell(&mut told).is_none());
        assert_eq!(told.folders["a"].1, stamp);
        assert!(told.unread["a"].contains("more than"));
        assert!(tell(&mut told).is_none());

        // What else changes is told meanwhile, and the file once it can be read.
        let _socket = std::os::unix::net::UnixListener::bind(dir.path().join("git.sock")).unwrap();
        let line = tell(&mut told).unwrap();
        assert_eq!((line[0].sockets.len(), &line[0].files), (1, &None));
        assert!(tell(&mut told).is_none());
        std::fs::write(&config, "[y]\n").unwrap();
        assert!(tell(&mut told).unwrap()[0].files.is_some());
        assert!(told.unread.is_empty());
    }

    #[test]
    fn a_first_word_comes_with_a_file_that_cannot_be_read_too() {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(dir.path().join("gitconfig")).unwrap();
        file.set_len(MAX_FOLDER_BYTES + 1).unwrap();
        let mut told = Told::default();
        let mut tell = || told.tell("w", [("a".to_owned(), dir.path().to_owned())].into_iter());
        assert_eq!(tell().unwrap()[0].files, None);
        assert!(tell().is_none());
        assert!(Told::default().tell("w", std::iter::empty()).is_some());
    }
}
