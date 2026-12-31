//! The coordinator's proxies (docs/dev/coordinator-proxies.md): the
//! `claude-proxy` and `git-proxy` plugins of `coordinator.toml`, which hold
//! the owner's logins and shared MCP servers on the coordinator's host.
//!
//! Their targets are each linked worker's own, from that worker's own code:
//! the coordinator asks the worker the plugin's question (`proxy_call`) and
//! passes its answer on, each target's id, person, and folder wrapped as
//! that worker's ([`wrap`]), as the fleet wraps listings. Reports go back to
//! each worker, its part unwrapped, and its people's own names and reloads
//! are asked of it. Nothing here decides who gets what: the worker's
//! sharing store and resolver do.
//!
//! Each target has a folder here (`p/KEY`); a worker mirrors its
//! sockets and files into the target's folder on its side ([`Told`],
//! `Own::ProxyFolders`), and each connection to one of those sockets
//! arrives as a pipe on its link (`Own::Connect`), joined here to a socket
//! in that worker's own target's folder only ([`socket`]).

use super::serve::Coordinator;
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use vendetta_base::link::wire::{File, Folder};
use vendetta_protocol::{Welcome, rpc::coordinator::Proxies};

pub const CLAUDE: &str = "claude-proxy";
pub const GIT: &str = "git-proxy";
pub const TOOLS: &str = "tools";
use vendetta_base::proxies::HOST;

/// How often a proxy plugin hears that the workers or their targets changed.
pub(super) const WATCH: Duration = Duration::from_millis(500);
/// How long a worker has to answer one of its proxies' questions.
const CALL: Duration = Duration::from_secs(10);
/// A gitconfig's size, at most.
const MAX_FOLDER_BYTES: u64 = 16 * 1024 * 1024;
/// The files one `proxy_folders` line carries, at most; the rest follow.
const LINE_BYTES: u64 = 24 * 1024 * 1024;

/// What `coordinator.toml` runs: the Claude proxy, and the git proxy's hosts.
pub fn offered(plugins: &toml::Table) -> Proxies {
    let on = |name: &str| {
        plugins
            .get(name)
            .is_some_and(|table| table.get("enabled").and_then(toml::Value::as_bool) != Some(false))
    };
    Proxies {
        claude: on(CLAUDE),
        // On with no table: a coordinator runs it by default.
        tools: !plugins.contains_key(TOOLS) || on(TOOLS),
        git: if on(GIT) {
            plugins[GIT]
                .get("hosts")
                .and_then(toml::Value::as_table)
                .map(|hosts| hosts.keys().cloned().collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        },
    }
}

/// Whether `plugin` is one of the coordinator's proxies, or its tools
/// plugin, which has no targets of its own and offers its gateway to the
/// fleet (`super::tools`).
pub(crate) fn is_proxy(plugin: &str) -> bool {
    plugin == CLAUDE || plugin == GIT || plugin == TOOLS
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

/// A worker's target's folder here, `p/KEY`: short, since a socket's path
/// is at most 107 bytes and a shared server's is `shared/mcp/NAME.sock` in it.
pub fn folder(worker: &str, id: &str) -> PathBuf {
    let key = super::digest(&format!("{worker}/{id}"));
    super::state_directory().join("p").join(&key[..12])
}

/// A worker's target as the plugins see it.
fn wrap(worker: &str, mut target: Value) -> Option<Value> {
    let id = target["id"].as_str()?.to_owned();
    target["id"] = json!(wrap_id(worker, &id));
    target["instance"] = json!(wrap_person(worker, target["instance"].as_str()));
    target["dir"] = json!(folder(worker, &id));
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

    /// Worker `worker`'s target ids of either proxy.
    fn ids(&self, worker: &str) -> BTreeSet<String> {
        let known = self.known.lock().unwrap();
        known
            .get(worker)
            .into_iter()
            .flat_map(|known| known.claude.iter().chain(&known.git))
            .filter_map(|target| target["id"].as_str().map(str::to_owned))
            .collect()
    }

    /// Whether worker `worker`'s targets were asked since the coordinator started.
    fn knows(&self, worker: &str) -> bool {
        self.known.lock().unwrap().contains_key(worker)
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

/// The socket a worker's pipe joins: `socket` in the folder of one of its
/// own targets, never another worker's or a path it names. A worker that
/// relinks to a coordinator just started connects at once, as it was told
/// its sockets before: its pipe waits for the proxy to learn its targets
/// and bind there ([`vendetta_link::pipes::join_wait`]), never refused.
pub fn socket(
    coordinator: &Coordinator,
    worker: &str,
    target: &str,
    socket: &str,
) -> Option<PathBuf> {
    if !valid_socket(socket) || !vendetta_protocol::rpc::coordinator::valid_worker_id(worker) {
        return None;
    }
    let git = is_git(socket);
    let proxies = of(&coordinator.proxies, &coordinator.registry, worker);
    let offered = if git {
        !proxies.git.is_empty()
    } else {
        proxies.claude
    };
    (offered && coordinator.proxy_targets.may_join(worker, git, target))
        .then(|| folder(worker, target).join(socket))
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
        "proxy_targets" if plugin == CLAUDE => targets(coordinator, plugin),
        "git_targets" if plugin == GIT => targets(coordinator, plugin),
        "proxy_report" if plugin == CLAUDE => {
            report(coordinator, "proxy_report", params);
            json!({})
        }
        "git_report" if plugin == GIT => {
            report(coordinator, "git_report", params);
            json!({})
        }
        "people" => people(coordinator),
        // Items of its own in a provider, and the references it reads.
        method if vendetta_secrets::plugin_api::serves(method) => {
            super::plugin_secrets::serve(coordinator, plugin, method, params)?
        }
        vendetta_protocol::secrets::SECRET_CONFIG => {
            super::plugins::secret_config(coordinator, plugin, params)?
        }
        // The coordinator's gateway serves the fleet only: no targets here.
        "tools_targets" if plugin == TOOLS => json!({"targets": []}),
        "tools_report" | "share_items_report" if plugin == TOOLS => json!({}),
        // The coordinator's proxy refreshes its own login; nothing is synced to it.
        "claude_sync" if plugin == CLAUDE => json!({"synced": false}),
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

// The folders a worker mirrors.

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

/// What one link last told its worker of its folders.
#[derive(Default)]
pub struct Told {
    folders: BTreeMap<String, (Vec<String>, String)>,
    first: bool,
    /// Why a target's files could not be read, said once.
    unread: BTreeMap<String, String>,
}

impl Told {
    /// The `proxy_folders` line for worker `id`, when anything changed
    /// since this link last told it; always once at first, once its targets
    /// are known, so a coordinator just started never tells it it has none.
    pub fn next(&mut self, coordinator: &Coordinator, id: &str) -> Option<super::Own> {
        if !coordinator.proxy_targets.knows(id) {
            return None;
        }
        let targets = coordinator.proxy_targets.ids(id).into_iter();
        self.tell(
            id,
            targets.map(|target| {
                let folder = folder(id, &target);
                (target, folder)
            }),
        )
        .map(|folders| super::Own::ProxyFolders { folders })
    }

    /// What of `targets`, each with its folder here, is new to the worker: a
    /// file that could not be read is told at the pass that can.
    fn tell(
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
                                eprintln!("Coordinator proxies: {target} of worker {id}: {why}");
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
    fn the_config_says_which_proxies_run_and_the_git_hosts() {
        let plugins: toml::Table = toml::from_str(
            "[claude-proxy]\n[git-proxy.hosts.\"git.example.dev\"]\ntoken = [\"true\"]\n[app]\n",
        )
        .unwrap();
        assert_eq!(
            offered(&plugins),
            Proxies {
                claude: true,
                git: vec!["git.example.dev".into()],
                tools: true,
            }
        );
        // `tools` runs on a coordinator with no table, and not when it is off.
        let off: toml::Table = toml::from_str(
            "[claude-proxy]\nenabled = false\n[git-proxy]\n[tools]\nenabled = false\n",
        )
        .unwrap();
        assert!(!offered(&off).any());
        let bare = offered(&toml::Table::new());
        assert!(bare.tools && !bare.claude && bare.git.is_empty());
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
        assert_ne!(theirs["dir"], host["dir"]);
        // Short, for its sockets' paths.
        let key = Path::new(theirs["dir"].as_str().unwrap())
            .file_name()
            .unwrap();
        assert_eq!(key.len(), 12);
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
