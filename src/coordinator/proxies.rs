//! The coordinator's proxies (docs/dev/coordinator-proxies.md): the
//! `claude-proxy` and `git-proxy` plugins of `coordinator.toml`, which hold
//! the owner's logins and shared MCP servers on the coordinator's computer.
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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::BufReader,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use vendetta_protocol::{Event, Frame, Welcome, rpc::coordinator::Proxies};

pub const CLAUDE: &str = "claude-proxy";
pub const GIT: &str = "git-proxy";
/// A worker's own target for its host's agents: the folder it serves them in.
pub const HOST: &str = "host";

/// How often a proxy plugin hears that the workers or their targets changed.
const WATCH: Duration = Duration::from_millis(500);
/// How long a worker has to answer one of its proxies' questions.
const CALL: Duration = Duration::from_secs(10);
/// A folder's files, at most: past either, they are not mirrored.
const MAX_FILES: usize = 4096;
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

/// Whether `plugin` is one of the coordinator's proxies.
pub fn is_proxy(plugin: &str) -> bool {
    plugin == CLAUDE || plugin == GIT
}

// What a target's folder holds, as both sides name it.

/// One target's folder: the sockets the proxies serve in it, and its files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub target: String,
    pub sockets: Vec<String>,
    /// Every file, when they changed since this link last heard them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<File>>,
}

/// A file of a folder: its contents, base64, or a symbolic link's target;
/// with neither, a folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: String,
    pub mode: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

fn plain(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part.len() <= 128
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+@".contains(&b))
}

/// A socket of a target's folder: the Claude proxy's, the git proxy's, or a
/// shared MCP server's.
pub fn valid_socket(name: &str) -> bool {
    match name {
        "claude.sock" | "git.sock" => true,
        _ => name
            .strip_prefix("shared/mcp/")
            .is_some_and(|file| plain(file) && file.ends_with(".sock")),
    }
}

/// A file of a target's folder: the git proxy's `gitconfig`, or what the
/// Claude proxy shares, under `shared/`.
pub fn valid_file(path: &str) -> bool {
    path == "gitconfig"
        || path
            .strip_prefix("shared/")
            .is_some_and(|rest| rest.len() <= 512 && rest.split('/').all(plain))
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
fn folder(worker: &str, id: &str) -> PathBuf {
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
}

impl Known {
    fn of(&mut self, plugin: &str) -> &mut Vec<Value> {
        if plugin == CLAUDE {
            &mut self.claude
        } else {
            &mut self.git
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

    fn has(&self, worker: &str, git: bool, id: &str) -> bool {
        let known = self.known.lock().unwrap();
        known.get(worker).is_some_and(|known| {
            let targets = if git { &known.git } else { &known.claude };
            targets.iter().any(|target| target["id"] == id)
        })
    }
}

/// The socket a worker's pipe joins: `socket` in the folder of one of its
/// own targets, never another worker's or a path it names.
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
    let offered = if git {
        !coordinator.proxies.git.is_empty()
    } else {
        coordinator.proxies.claude
    };
    (offered && coordinator.proxy_targets.has(worker, git, target))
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
                scope.spawn(move || (id.clone(), ask(link, method, params.clone())))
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
    let Ok(link) = coordinator.router.link(id) else {
        return;
    };
    let id = id.to_owned();
    let spawned = thread::Builder::new()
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
        match answer {
            Ok(answer) => {
                *known.entry(id).or_default().of(plugin) =
                    answer["targets"].as_array().cloned().unwrap_or_default();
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

/// A report's part for worker `id`: the source whole, its targets unwrapped.
fn part(report: &Value, id: &str) -> Value {
    let targets: Vec<Value> = report["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|target| unwrap_target(id, target))
        .collect();
    json!({"source": report["source"], "targets": targets})
}

/// Own names asked of a person or a worker's machines, said again for the
/// worker they are of.
fn clashes_part(report: &Value, id: &str) -> Value {
    let clashes: Vec<Value> = report["clashes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let (of, person) = unwrap(entry["person"].as_str()?)?;
            // A worker's machines as one: each machine's entry, never the whole's.
            (of == id && (person.is_some() || !entry["machine"].is_null())).then(|| {
                let mut entry = entry.clone();
                entry["person"] = json!(person);
                entry
            })
        })
        .collect();
    json!({ "clashes": clashes })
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
        tell(coordinator, &id, method, report_part(method, &params, &id));
    }
}

fn report_part(method: &str, report: &Value, id: &str) -> Value {
    match method {
        "proxy_report" | "git_report" => part(report, id),
        "share_clashes_report" => clashes_part(report, id),
        // The admin's skills and servers, the same for every worker.
        _ => report.clone(),
    }
}

/// A worker just linked: its targets are asked again, and it hears the
/// plugins' last reports.
pub fn linked(coordinator: &Coordinator, id: &str) {
    coordinator.proxy_targets.changed();
    let reports = coordinator.proxy_targets.reports.lock().unwrap().clone();
    for (method, report) in reports {
        tell(coordinator, id, method, report_part(method, &report, id));
    }
}

/// Each person's and each worker's machines' own names, from every worker:
/// a worker's machines as the person `worker:ID`, its people as
/// `worker:ID/NAME`, each asked through [`service`].
fn clash_names(coordinator: &Coordinator) -> Value {
    let mut people = serde_json::Map::new();
    for (id, answer) in ask_all(coordinator, "share_clash_names", &json!({})) {
        let Ok(answer) = answer else { continue };
        for (person, names) in answer["people"].as_object().into_iter().flatten() {
            people.insert(wrap_person(&id, Some(person)), names.clone());
        }
        people.insert(wrap_person(&id, None), answer["machines"].clone());
    }
    json!({"people": people, "machines": {"skills": [], "mcp": []}})
}

/// A service call the plugin makes `at` a person, as [`clash_names`] and
/// the targets name them: sent to that worker, for its machines or one of
/// its people. The coordinator itself has none.
fn service(coordinator: &Coordinator, mut params: Value) -> Result<Value> {
    let Some(person) = params["at"]["person"].as_str().map(str::to_owned) else {
        return Ok(json!({}));
    };
    let (worker, inner) = unwrap(&person).context("No such person")?;
    match inner {
        Some(inner) => params["at"] = json!({"person": inner}),
        None => {
            params.as_object_mut().map(|params| params.remove("at"));
        }
    }
    let link = coordinator.router.link(worker)?;
    ask(&link, "service_call", params).map_err(|error| {
        if vendetta_protocol::uncertain(&error) {
            anyhow::anyhow!("service_uncertain: {error:#}")
        } else {
            error
        }
    })
}

/// The admin's people as the Master's worker has them, else the first
/// linked worker's: the plugin names the admin by them.
fn people(coordinator: &Coordinator) -> Value {
    let master = coordinator.master.resolve(&coordinator.registry);
    let mut linked = coordinator.router.all();
    linked.sort_by_key(|(id, _, _)| master.as_ref().is_none_or(|master| &master.id != id));
    linked
        .first()
        .and_then(|(_, _, link)| ask(link, "people", json!({})).ok())
        .unwrap_or_else(|| json!({"people": []}))
}

fn answer(coordinator: &Coordinator, plugin: &str, method: &str, params: Value) -> Result<Value> {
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
        "share_items_report" if plugin == CLAUDE => {
            report(coordinator, "share_items_report", params);
            json!({})
        }
        "share_clashes_report" if plugin == CLAUDE => {
            report(coordinator, "share_clashes_report", params);
            json!({})
        }
        "share_clash_names" if plugin == CLAUDE => clash_names(coordinator),
        "service_call" if plugin == CLAUDE => service(coordinator, params)?,
        "people" => people(coordinator),
        // The coordinator's proxy refreshes its own login; nothing is synced to it.
        "claude_sync" if plugin == CLAUDE => json!({"synced": false}),
        // Its own pages: each worker shows its part of the reports.
        "subscribe" | "report_health" | "ui_set_page" | "ui_set_contributions" => json!({}),
        _ => bail!("{method} is not served to a coordinator's {plugin}"),
    })
}

/// Serves one of a proxy plugin's control connections until it ends. A
/// change in the enrolled workers or in a worker's targets is told as
/// `proxy_targets`, so a new target is served within a moment.
pub fn serve(stream: UnixStream, plugin: &str, coordinator: &Arc<Coordinator>) -> Result<()> {
    let connection = super::serve::Connection::new(&stream)?;
    let done = Arc::new(AtomicBool::new(false));
    let mut reader = BufReader::new(stream);
    let mut watching = false;
    let result = (|| -> Result<()> {
        while let Some(frame) = vendetta_protocol::read_frame(&mut reader)? {
            let Frame::Request { id, method, params } = frame else {
                continue;
            };
            let result = answer(coordinator, plugin, &method, params);
            connection.write(&Frame::response(id, result, "The answer is too large"));
            if method == "subscribe" && !watching {
                watching = true;
                let mut told = watched(coordinator);
                let (connection, done) = (connection.clone(), done.clone());
                let coordinator = Arc::downgrade(coordinator);
                thread::Builder::new()
                    .name("proxy targets".into())
                    .spawn(move || {
                        while !done.load(Ordering::Acquire) {
                            thread::sleep(WATCH);
                            let Some(coordinator) = coordinator.upgrade() else {
                                return;
                            };
                            let now = watched(&coordinator);
                            if now != told {
                                told = now;
                                connection.event(Event::ProxyTargets);
                            }
                        }
                    })
                    .context("Start the proxy's watch")?;
            }
        }
        Ok(())
    })();
    done.store(true, Ordering::Release);
    result
}

fn watched(coordinator: &Coordinator) -> (BTreeSet<String>, u64) {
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
    let mut sockets = Vec::new();
    for sub in ["", "shared/mcp"] {
        for entry in std::fs::read_dir(dir.join(sub))
            .into_iter()
            .flatten()
            .flatten()
        {
            let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let name = if sub.is_empty() {
                file
            } else {
                format!("{sub}/{file}")
            };
            if entry
                .file_type()
                .is_ok_and(|kind| kind.is_socket() && !kind.is_symlink())
                && valid_socket(&name)
            {
                sockets.push(name);
            }
        }
    }
    sockets.sort();
    let mut stamp = String::new();
    for (path, metadata) in files(dir) {
        stamp.push_str(&format!(
            "{path}\0{}\0{}\0{}\0{}\n",
            metadata.mode(),
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec()
        ));
    }
    Scanned { sockets, stamp }
}

/// A folder's files and folders with their metadata, symbolic links not
/// followed: its `gitconfig` and everything under `shared/` but sockets.
fn files(dir: &Path) -> Vec<(String, std::fs::Metadata)> {
    fn walk(root: &Path, at: &Path, found: &mut Vec<(String, std::fs::Metadata)>) {
        let Ok(entries) = std::fs::read_dir(at) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            let Some(path) = entry
                .path()
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .map(str::to_owned)
            else {
                continue;
            };
            // A proxy's file caught while it writes it comes once it is whole.
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".tmp-")
                || (name.starts_with('.') && (name.ends_with(".tmp") || name.ends_with(".link")))
            {
                continue;
            }
            if !valid_file(&path) || found.len() >= MAX_FILES {
                continue;
            }
            if metadata.is_dir() {
                found.push((path, metadata));
                walk(root, &entry.path(), found);
            } else if metadata.is_file() || metadata.is_symlink() {
                found.push((path, metadata));
            }
        }
    }
    let mut found = Vec::new();
    if let Ok(metadata) = std::fs::symlink_metadata(dir.join("gitconfig"))
        && metadata.is_file()
    {
        found.push(("gitconfig".to_owned(), metadata));
    }
    walk(dir, &dir.join("shared"), &mut found);
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// A folder's files, read; none past the bounds.
fn read(dir: &Path) -> Result<Vec<File>> {
    let mut total = 0;
    let mut read = Vec::new();
    for (path, metadata) in files(dir) {
        let full = dir.join(&path);
        let mode = metadata.mode() & 0o777;
        if metadata.is_dir() {
            read.push(File {
                path,
                mode,
                data: None,
                link: None,
            });
            continue;
        }
        if metadata.is_symlink() {
            let link = std::fs::read_link(&full)?;
            read.push(File {
                path,
                mode,
                data: None,
                link: Some(link.to_str().context("A link's target is text")?.to_owned()),
            });
            continue;
        }
        total += metadata.len();
        anyhow::ensure!(
            total <= MAX_FOLDER_BYTES,
            "{} holds more than {} MiB",
            dir.display(),
            MAX_FOLDER_BYTES >> 20
        );
        let bytes = std::fs::read(&full).with_context(|| format!("Read {}", full.display()))?;
        read.push(File {
            path,
            mode,
            data: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
            link: None,
        });
    }
    Ok(read)
}

/// What one link last told its worker of its folders.
#[derive(Default)]
pub struct Told {
    folders: BTreeMap<String, (Vec<String>, String)>,
    first: bool,
}

impl Told {
    /// The `proxy_folders` line for worker `id`, when anything changed
    /// since this link last told it; always once at first, once its targets
    /// are known, so a coordinator just started never tells it it has none.
    pub fn next(&mut self, coordinator: &Coordinator, id: &str) -> Option<super::Own> {
        if !coordinator.proxy_targets.knows(id) {
            return None;
        }
        let ids = coordinator.proxy_targets.ids(id);
        let mut now = BTreeMap::new();
        for target in ids {
            let scanned = scan(&folder(id, &target));
            now.insert(target, (scanned.sockets, scanned.stamp));
        }
        if self.first && now == self.folders {
            return None;
        }
        self.first = true;
        let mut budget = LINE_BYTES;
        let mut folders = Vec::new();
        let mut told = BTreeMap::new();
        for (target, (sockets, stamp)) in now {
            let before = self.folders.get(&target);
            let mut files = None;
            let mut kept = stamp.clone();
            // A folder the proxies have not made yet leaves the worker's files as they are.
            let made = folder(id, &target).is_dir();
            if !made {
                kept = before.map(|(_, before)| before.clone()).unwrap_or_default();
            } else if before.is_none_or(|(_, before)| *before != stamp) {
                let size: u64 = stamp
                    .lines()
                    .filter_map(|line| line.split('\0').nth(2)?.parse::<u64>().ok())
                    .sum();
                if size <= budget {
                    match read(&folder(id, &target)) {
                        Ok(read) => {
                            budget -= size;
                            files = Some(read);
                        }
                        Err(error) => {
                            eprintln!("Coordinator proxies: {target} of worker {id}: {error:#}");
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
        self.folders = told;
        Some(super::Own::ProxyFolders { folders })
    }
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
                git: vec!["git.example.dev".into()]
            }
        );
        let off: toml::Table =
            toml::from_str("[claude-proxy]\nenabled = false\n[git-proxy]\n").unwrap();
        assert!(!offered(&off).any());
        assert!(!offered(&toml::Table::new()).any());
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
            json!({"id": "instance:ana/machine:shop", "instance": "ana", "dir": "/w/x"}),
        )
        .unwrap();
        assert_eq!(
            theirs["id"],
            "worker:00112233aabbccdd/instance:ana/machine:shop"
        );
        assert_eq!(theirs["instance"], "worker:00112233aabbccdd/ana");
        assert_ne!(theirs["dir"], host["dir"]);
        // Short, for its sockets' paths.
        let key = Path::new(theirs["dir"].as_str().unwrap())
            .file_name()
            .unwrap();
        assert_eq!(key.len(), 12);
        let report = json!({"source": {"present": true}, "targets": [
            {"id": host["id"], "instance": host["instance"], "requests": 1},
            {"id": theirs["id"], "instance": theirs["instance"], "requests": 2},
            {"id": "worker:ffffffffffffffff/machine:lab", "instance": "worker:ffffffffffffffff"},
        ]});
        assert_eq!(
            part(&report, id),
            json!({"source": {"present": true}, "targets": [
                {"id": "host", "instance": null, "requests": 1},
                {"id": "instance:ana/machine:shop", "instance": "ana", "requests": 2},
            ]})
        );
        let clashes = json!({"clashes": [
            {"person": "worker:00112233aabbccdd", "machine": null, "skills": [], "mcp": []},
            {"person": "worker:00112233aabbccdd", "machine": "lab", "skills": [], "mcp": []},
            {"person": "worker:00112233aabbccdd/ana", "machine": null, "skills": ["x"], "mcp": []},
            {"person": "worker:ffffffffffffffff/bo", "machine": null, "skills": [], "mcp": []},
        ]});
        assert_eq!(
            clashes_part(&clashes, id),
            json!({"clashes": [
                {"person": null, "machine": "lab", "skills": [], "mcp": []},
                {"person": "ana", "machine": null, "skills": ["x"], "mcp": []},
            ]})
        );
    }

    #[test]
    fn a_folder_holds_only_proxy_sockets_and_shared_files() {
        for good in ["claude.sock", "git.sock", "shared/mcp/0123abcd.sock"] {
            assert!(valid_socket(good), "{good}");
        }
        for bad in [
            "x.sock",
            "shared/mcp/../git.sock",
            "shared/x.sock",
            "/claude.sock",
        ] {
            assert!(!valid_socket(bad), "{bad}");
        }
        for good in [
            "gitconfig",
            "shared/plugin/.mcp.json",
            "shared/plugin/.claude-plugin/plugin.json",
            "shared/state.json",
        ] {
            assert!(valid_file(good), "{good}");
        }
        for bad in ["shared/../x", "shared//x", "x", "shared/./x", "/etc/passwd"] {
            assert!(!valid_file(bad), "{bad}");
        }
        assert!(is_git("git.sock") && is_git("gitconfig") && !is_git("claude.sock"));
    }

    #[test]
    fn a_scan_finds_the_sockets_and_reads_the_files_links_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("shared/mcp")).unwrap();
        std::fs::create_dir_all(root.join("shared/store/notes-1")).unwrap();
        std::fs::create_dir_all(root.join("shared/plugin/skills")).unwrap();
        let _a = std::os::unix::net::UnixListener::bind(root.join("claude.sock")).unwrap();
        let _b = std::os::unix::net::UnixListener::bind(root.join("shared/mcp/abc.sock")).unwrap();
        std::fs::write(root.join("gitconfig"), "[x]\n").unwrap();
        std::fs::write(root.join("shared/store/notes-1/SKILL.md"), "notes").unwrap();
        std::os::unix::fs::symlink(
            "../../store/notes-1",
            root.join("shared/plugin/skills/notes"),
        )
        .unwrap();
        let scanned = scan(root);
        assert_eq!(scanned.sockets, ["claude.sock", "shared/mcp/abc.sock"]);
        let files = read(root).unwrap();
        let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "gitconfig",
                "shared/mcp",
                "shared/plugin",
                "shared/plugin/skills",
                "shared/plugin/skills/notes",
                "shared/store",
                "shared/store/notes-1",
                "shared/store/notes-1/SKILL.md"
            ]
        );
        assert_eq!(files[4].link.as_deref(), Some("../../store/notes-1"));
        assert_eq!(files[7].data.as_deref(), Some("bm90ZXM="));
        assert!(files[1].data.is_none() && files[1].link.is_none());
        // Unchanged, the same stamp; a file changed, another.
        assert_eq!(scan(root).stamp, scanned.stamp);
        std::fs::write(root.join("gitconfig"), "[y]\nmore\n").unwrap();
        assert_ne!(scan(root).stamp, scanned.stamp);
    }
}
