//! Worker shared-layer configuration filtering and loading.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use toml::de::{DeTable, DeValue};
use vendetta_protocol::config::{
    ENFORCED, coordinator_path, joined, merge, shared_path, worker_plugins_from_coordinator,
};
use vendetta_protocol::shared_keys::{PLUGIN_CORE_KEYS, leaves};

type FileStamp = (u64, u64, i64, i64);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
    }
    #[cfg(not(unix))]
    {
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some((
            0,
            meta.len(),
            mtime.as_secs() as i64,
            mtime.subsec_nanos() as i64,
        ))
    }
}

struct SameHostCache {
    enrollment_path: PathBuf,
    workers_path: PathBuf,
    enrollment_stamp: Option<FileStamp>,
    workers_stamp: Option<FileStamp>,
    same_host: bool,
}

vendetta_instance::instance_local! {
    static SAME_HOST_CACHE: Mutex<Option<SameHostCache>> = Mutex::new(None);
}

#[derive(serde::Deserialize)]
struct EnrollmentRecord {
    worker_id: String,
    token: String,
}

#[derive(serde::Deserialize)]
struct WorkersFile {
    #[serde(default)]
    workers: Vec<WorkerRecord>,
}

#[derive(serde::Deserialize)]
struct WorkerRecord {
    id: String,
    token_sha256: String,
}

fn sha256_hex(value: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether this worker's enrollment matches an active worker in the
/// coordinator on this same computer (`vendetta-coordinator/workers.json`),
/// decided solely from the files on disk (never whether the coordinator
/// answers now). Re-reads only when either file's stamp changes.
pub fn same_host_coordinator() -> bool {
    let state = crate::state_directory();
    let enrollment_path = state.join("coordinator/enrollment.json");
    let workers_path = state
        .with_file_name("vendetta-coordinator")
        .join("workers.json");
    let enrollment_stamp = file_stamp(&enrollment_path);
    let workers_stamp = file_stamp(&workers_path);
    {
        let cache = SAME_HOST_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = cache.as_ref()
            && cached.enrollment_path == enrollment_path
            && cached.workers_path == workers_path
            && cached.enrollment_stamp == enrollment_stamp
            && cached.workers_stamp == workers_stamp
        {
            return cached.same_host;
        }
    }
    let same_host = (|| -> Option<bool> {
        enrollment_stamp?;
        workers_stamp?;
        let enrolled: EnrollmentRecord =
            serde_json::from_slice(&std::fs::read(&enrollment_path).ok()?).ok()?;
        let workers: WorkersFile =
            serde_json::from_slice(&std::fs::read(&workers_path).ok()?).ok()?;
        let digest = sha256_hex(&enrolled.token);
        Some(
            workers
                .workers
                .iter()
                .any(|worker| worker.id == enrolled.worker_id && worker.token_sha256 == digest),
        )
    })()
    .unwrap_or(false);
    *SAME_HOST_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(SameHostCache {
        enrollment_path,
        workers_path,
        enrollment_stamp,
        workers_stamp,
        same_host,
    });
    same_host
}

vendetta_instance::instance_local! {
    static LAST_COORDINATOR_PROBLEM: Mutex<Option<String>> = Mutex::new(None);
}

vendetta_instance::instance_local! {
    static COORDINATOR_PROBLEM_LOGS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
}

/// Records or clears a problem reading or applying `coordinator.toml` on the
/// worker side: logs once when the problem changes so repeated config reads
/// never spam stderr, and lets the worker's reload loop surface it as a config alert.
pub fn report_coordinator_problem(problem: Option<String>) {
    let mut last = LAST_COORDINATOR_PROBLEM
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if *last != problem {
        if let Some(reason) = &problem {
            eprintln!("Warning: {reason}");
            COORDINATOR_PROBLEM_LOGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        *last = problem;
    }
}

/// How many times a `coordinator.toml` problem was logged in this instance.
pub fn coordinator_problem_logs() -> usize {
    COORDINATOR_PROBLEM_LOGS.load(std::sync::atomic::Ordering::Relaxed)
}

/// The current problem reading or applying `coordinator.toml`, if any.
pub fn coordinator_problem() -> Option<String> {
    LAST_COORDINATOR_PROBLEM
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Reads the `[plugins.*]` tables from `coordinator.toml` beside `config_path`
/// that apply to this worker (every plugin outside `COORDINATOR_PLUGINS`), when
/// `own` is a joined owner worker on the coordinator's own computer. Returns
/// `Err(reason)` when `coordinator.toml` cannot be read or parsed, without
/// mutating the reported problem state so the caller can report once at the
/// end of a full read.
pub fn read_local_coordinator_plugins(
    config_path: &Path,
    own: &toml::Table,
) -> Result<Option<toml::Table>, String> {
    if !joined(own) || own.contains_key("person") || !same_host_coordinator() {
        return Ok(None);
    }
    let coord_path = coordinator_path(config_path);
    let parsed = match std::fs::read_to_string(&coord_path) {
        Ok(text) => {
            table(&text).map_err(|error| format!("{} ignored: {error:#}", coord_path.display()))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!("Read {} ignored: {error:#}", coord_path.display()));
        }
    };
    let plugins = worker_plugins_from_coordinator(&parsed);
    Ok((!plugins.is_empty()).then_some(plugins))
}

/// The `[plugins.*]` tables from `coordinator.toml` beside `config_path` that
/// apply to this worker, skipping an unreadable or invalid file.
pub fn local_coordinator_plugins(config_path: &Path, own: &toml::Table) -> Option<toml::Table> {
    read_local_coordinator_plugins(config_path, own)
        .ok()
        .flatten()
}

/// `shared`, a `shared.toml` as read, with only what the shared layer may
/// set ([`crate::shared_keys`]) and its enforced keys: a stale or edited
/// file never sets a host-only key.
pub fn shareable(mut shared: toml::Table) -> toml::Table {
    let enforced: Vec<(String, toml::Value)> = ENFORCED
        .iter()
        .filter_map(|key| Some((key.to_string(), shared.remove(*key)?)))
        .collect();
    let (mut kept, _ignored) = crate::shared_keys::keep_shareable(&shared);
    kept.extend(enforced);
    kept
}

/// The effective config of a worker whose own file is `own`: alone, or,
/// joined, over its shared layer (`shared`, none read yet counting as
/// empty), per key, the enforced keys the shared layer's alone.
pub fn layered(own: toml::Table, shared: Option<toml::Table>) -> toml::Table {
    layered_with_coordinator(own, None, shared)
}

/// The effective config of a worker whose own file is `own`, over
/// `coordinator_plugins` (non-coordinator `[plugins.*]` from `coordinator.toml`
/// on the coordinator's own computer) over `shared` (`shared.toml`), per key,
/// with enforced keys the shared layer's alone.
pub fn layered_with_coordinator(
    mut own: toml::Table,
    coordinator_plugins: Option<toml::Table>,
    shared: Option<toml::Table>,
) -> toml::Table {
    if !joined(&own) {
        return own;
    }
    for key in ENFORCED {
        own.remove(*key);
    }
    let mut base = shared.map(shareable).unwrap_or_default();
    off_unless_enabled(&mut base, &own, coordinator_plugins.as_ref());
    if let Some(coordinator) = coordinator_plugins {
        merge(&mut base, coordinator);
    }
    merge(&mut base, own);
    base
}

/// A plugin's table only the shared layer gives, without its `enabled`, is
/// off: a shared preference never starts a plugin this worker does not run.
/// A shipped harness, on without a table, is left as it is.
fn off_unless_enabled(
    shared: &mut toml::Table,
    own: &toml::Table,
    coordinator_plugins: Option<&toml::Table>,
) {
    let Some(plugins) = shared
        .get_mut("plugins")
        .and_then(toml::Value::as_table_mut)
    else {
        return;
    };
    let own = own.get("plugins").and_then(toml::Value::as_table);
    let coord = coordinator_plugins
        .and_then(|table| table.get("plugins"))
        .and_then(toml::Value::as_table);
    for (name, table) in plugins.iter_mut() {
        if name.starts_with("harness-")
            || own.is_some_and(|own| own.contains_key(name))
            || coord.is_some_and(|coord| coord.contains_key(name))
        {
            continue;
        }
        if let Some(table) = table.as_table_mut() {
            table
                .entry("enabled")
                .or_insert(toml::Value::Boolean(false));
        }
    }
}

/// `raw`, the config file at `path`, with `coordinator.toml`'s worker plugin
/// tables (on the coordinator's computer) and the shared layer beside it, as
/// text; `raw` itself when nothing changes it, so its errors keep their lines.
pub fn layered_text(path: &std::path::Path, raw: &str) -> anyhow::Result<String> {
    Ok(layered_text_with_problem(path, raw)?.0)
}

/// [`layered_text`], plus any file-level problem reading or parsing
/// `coordinator.toml`, without updating the reported problem state.
pub fn layered_text_with_problem(
    path: &std::path::Path,
    raw: &str,
) -> anyhow::Result<(String, Option<String>)> {
    let (layers, coord_problem) = layers_with_problem(path, raw)?;
    let text = match layers {
        Some((own, coord, shared)) => {
            toml::to_string(&layered_with_coordinator(own, coord, shared))?
        }
        None => raw.to_owned(),
    };
    Ok((text, coord_problem))
}

/// A config file's own table, `coordinator.toml`'s worker plugin tables (when
/// on the coordinator's computer), and the shared layer beside it.
type Layers = (toml::Table, Option<toml::Table>, Option<toml::Table>);

/// `raw`, the config file at `path`, `coordinator.toml`'s worker plugin tables,
/// and the shared layer beside it; none when no layer changes it. Also returns
/// any file-level problem reading or parsing `coordinator.toml` without
/// mutating global state.
fn layers_with_problem(
    path: &std::path::Path,
    raw: &str,
) -> anyhow::Result<(Option<Layers>, Option<String>)> {
    use anyhow::Context;
    let Ok(own) = toml::from_str::<toml::Table>(raw) else {
        return Ok((None, None));
    };
    if !joined(&own) {
        return Ok((None, None));
    }
    let (coord, coord_problem) = match read_local_coordinator_plugins(path, &own) {
        Ok(coord) => (coord, None),
        Err(reason) => (None, Some(reason)),
    };
    let shared_path = shared_path(path);
    let shared = match std::fs::read_to_string(&shared_path) {
        Ok(text) => Some(table(&text).with_context(|| format!("Parse {}", shared_path.display()))?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).with_context(|| format!("Read {}", shared_path.display()));
        }
    };
    if coord.is_none() && shared.is_none() && !ENFORCED.iter().any(|key| own.contains_key(*key)) {
        return Ok((None, coord_problem));
    }
    Ok((Some((own, coord, shared)), coord_problem))
}

/// The config file `raw` at `path` as plugin `plugin` takes it: `read`, the
/// plugin's own parse and checks, over the file with `coordinator.toml`'s
/// worker plugin tables (on the coordinator's computer) and the shared layer
/// beside it. When that is refused, the shared settings `read` takes under this
/// worker's own config (and `coordinator.toml`) stay, and each other is left
/// out and logged, so a shared value never stops the plugin. When `read`
/// refuses the owner's own config whatever is shared, no shared setting is
/// logged. The error is then the file's own when the merged one is the same
/// fault; else the merged one, which may name a shared mistake alone, with the
/// file's own after it. The search runs again only once a file, or what `read`
/// says of it, changes.
pub fn read_plugin<T>(
    path: &std::path::Path,
    raw: &str,
    plugin: &str,
    read: impl Fn(&str) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let (layers, coord_problem) = layers_with_problem(path, raw)?;
    if let Some(reason) = coord_problem {
        report_coordinator_problem(Some(reason));
    }
    let Some((own, coord, shared)) = layers else {
        return read(raw);
    };
    let shared = shareable(shared.unwrap_or_default());
    let load = |shared: &toml::Table| {
        read(&toml::to_string(&layered_with_coordinator(
            own.clone(),
            coord.clone(),
            Some(shared.clone()),
        ))?)
    };
    let shared_path = shared_path(path);
    let error = match load(&shared) {
        Ok(read) => {
            report(&shared_path, Vec::new());
            return Ok(read);
        }
        Err(error) => error,
    };
    // If `coordinator.toml`'s table for this plugin caused the failure, drop
    // that table (logged once) so `config.toml` and `shared.toml` keep working.
    let mut coord = coord;
    if let Some(coord_table) = &mut coord
        && coord_table
            .get_mut("plugins")
            .and_then(toml::Value::as_table_mut)
            .and_then(|plugins| plugins.remove(plugin))
            .is_some()
    {
        let without =
            layered_with_coordinator(own.clone(), Some(coord_table.clone()), Some(shared.clone()));
        if let Ok(read) = toml::to_string(&without)
            .map_err(anyhow::Error::from)
            .and_then(|t| read(&t))
        {
            report_coordinator_problem(Some(format!(
                "{}: [plugins.{plugin}] ignored: {error:#}",
                coordinator_path(path).display()
            )));
            report(&shared_path, Vec::new());
            return Ok(read);
        }
    }
    let load = |shared: &toml::Table| {
        read(&toml::to_string(&layered_with_coordinator(
            own.clone(),
            coord.clone(),
            Some(shared.clone()),
        ))?)
    };
    let alone = if coord.is_some() {
        read(&toml::to_string(&layered_with_coordinator(
            own.clone(),
            coord.clone(),
            None,
        ))?)
        .err()
    } else {
        read(raw).err()
    };
    let reader = hash(&(path, plugin, std::any::type_name_of_val(&read)));
    let said = alone.as_ref().map(|alone| format!("{alone:#}"));
    let seen = hash(&(
        raw,
        format!("{coord:?}"),
        format!("{shared:?}"),
        format!("{error:#}"),
        said,
    ));
    let search = || {
        let loads = |shared: &toml::Table| load(shared).map(drop);
        let (base, its_own) = apart(shared.clone(), plugin, false);
        fitting(base, its_own, loads).or_else(|| {
            // The file is right alone: a setting outside the plugin's table is not.
            let (base, all) = apart(shared.clone(), plugin, true);
            alone.is_none().then(|| fitting(base, all, loads)).flatten()
        })
    };
    let tried = |(kept, ignored): (toml::Table, Vec<String>)| Some((load(&kept).ok()?, ignored));
    // One that no longer loads is stale: `read` may hold more than the files.
    let found = match remembered(reader, seen) {
        Some(None) => None,
        fit => fit.flatten().and_then(tried).or_else(|| {
            let fit = search();
            remember(reader, seen, fit.clone());
            fit.and_then(tried)
        }),
    };
    if let Some((read, ignored)) = found {
        report(&shared_path, ignored);
        return Ok(read);
    }
    Err(match alone {
        None => error,
        Some(alone) if fault(&alone) == fault(&error) => alone,
        // Alone it may only lack what the shared layer gives it, and merged only
        // a shared mistake may show: both are said.
        Some(alone) => anyhow::anyhow!("{error:#} (without the shared layer: {alone:#})"),
    })
}

/// `shared` without the settings of `plugin`'s table, or with `all` without
/// every one it may do without, and those settings. What the core reads of a
/// plugin and the enforced keys stay.
fn apart(mut shared: toml::Table, plugin: &str, all: bool) -> (toml::Table, Vec<Leaf>) {
    let mut out = toml::Table::new();
    if all {
        for (key, value) in std::mem::take(&mut shared) {
            if key == "plugins" || ENFORCED.contains(&key.as_str()) {
                shared.insert(key, value);
            } else {
                out.insert(key, value);
            }
        }
    }
    if let Some(table) = shared
        .get_mut("plugins")
        .and_then(|plugins| plugins.get_mut(plugin))
        .and_then(toml::Value::as_table_mut)
    {
        let mut its_own = toml::Table::new();
        for (key, value) in std::mem::take(table) {
            if PLUGIN_CORE_KEYS.contains(&key.as_str()) {
                table.insert(key, value);
            } else {
                its_own.insert(key, value);
            }
        }
        let plugins = toml::Table::from_iter([(plugin.to_owned(), its_own.into())]);
        out.insert("plugins".into(), plugins.into());
    }
    let mut found = Vec::new();
    leaves(&out, &mut Vec::new(), &mut found);
    let found = found
        .into_iter()
        .map(|(path, value)| (path, value.clone()))
        .collect();
    (shared, found)
}

/// What [`fitting`] found.
type Fit = Option<(toml::Table, Vec<String>)>;

/// What each reader's last search found, and of what.
static FOUND: Mutex<BTreeMap<u64, (u64, Fit)>> = Mutex::new(BTreeMap::new());

/// What `reader`'s last search found, while what it has `seen` is the same: a
/// plugin may read its config every second.
fn remembered(reader: u64, seen: u64) -> Option<Fit> {
    let found = FOUND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (before, fit) = found.get(&reader)?;
    (*before == seen).then(|| fit.clone())
}

fn remember(reader: u64, seen: u64, fit: Fit) {
    let mut found = FOUND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    found.insert(reader, (seen, fit));
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// `error` without the lines and keys [`unread`] names, which differ between a
/// file and the same settings merged and written again.
fn fault(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    let mut parts = text.split("line ");
    let mut said = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let numbered = part.starts_with(|first: char| first.is_ascii_digit());
        match part.split_once(": ").filter(|_| numbered) {
            Some((_, why)) => said.push_str(why),
            None => said.extend(["line ", part]),
        }
    }
    said
}

/// Logs why each shared setting was `ignored`, once while the reasons stay the
/// same: a plugin may read its config every second.
fn report(shared: &std::path::Path, ignored: Vec<String>) {
    static LAST: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if *last != ignored {
        for reason in &ignored {
            eprintln!("{}: a shared setting ignored: {reason}", shared.display());
            #[cfg(test)]
            layer_tests::LOGGED.with_borrow_mut(|logged| logged.push(reason.clone()));
        }
        *last = ignored;
    }
}

/// A setting's dotted path and its value.
pub type Leaf = (Vec<String>, toml::Value);

/// `base` with as many of `settings`, which `loads` refuses together, as it
/// takes, and why each other was left out. Each is tried on top of those taken
/// before it, then those left in pairs, for two only right together, until none
/// more fits. While nothing loads, `base` may need several of them at once: all
/// but each one are tried instead. `None` when still nothing does, so `base` is
/// what is wrong.
pub fn fitting(
    base: toml::Table,
    settings: Vec<Leaf>,
    loads: impl Fn(&toml::Table) -> anyhow::Result<()>,
) -> Option<(toml::Table, Vec<String>)> {
    let with = |taken: &toml::Table, more: &[&Leaf]| {
        let mut with = taken.clone();
        for (path, value) in more {
            insert(&mut with, path, value.clone());
        }
        with
    };
    let mut sound = loads(&base).is_ok();
    let mut taken = base;
    let mut left = settings;
    loop {
        let before = left.len();
        left.retain(|leaf| {
            let with = with(&taken, &[leaf]);
            let fits = loads(&with).is_ok();
            if fits {
                taken = with;
            }
            !fits
        });
        if left.len() < before {
            sound = true;
            continue;
        }
        if !sound {
            let (index, with) = (0..left.len()).find_map(|index| {
                let others: Vec<&Leaf> = left[..index].iter().chain(&left[index + 1..]).collect();
                let with = with(&taken, &others);
                loads(&with).is_ok().then_some((index, with))
            })?;
            (taken, left) = (with, vec![left.swap_remove(index)]);
            break;
        }
        let pair = (0..left.len())
            .flat_map(|second| (0..second).map(move |first| (first, second)))
            .find_map(|(first, second)| {
                let with = with(&taken, &[&left[first], &left[second]]);
                loads(&with).is_ok().then_some((first, second, with))
            });
        let Some((first, second, with)) = pair else {
            break;
        };
        taken = with;
        left.remove(second);
        left.remove(first);
    }
    let ignored = left
        .iter()
        .filter_map(|leaf| {
            let error = loads(&with(&taken, &[leaf])).err()?;
            Some(format!(
                "{} does not apply here: {error:#}",
                leaf.0.join(".")
            ))
        })
        .collect();
    Some((taken, ignored))
}

/// `value` at `path` in `table`, tables made on the way.
fn insert(table: &mut toml::Table, path: &[String], value: toml::Value) {
    let (last, parents) = path.split_last().expect("a key has a name");
    let mut at = table;
    for part in parents {
        at = at
            .entry(part.clone())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .expect("leaves never sit under a value");
    }
    at.insert(last.clone(), value);
}

/// `text` as TOML, or [`unread`]'s reason why it is not.
pub fn table(text: &str) -> anyhow::Result<toml::Table> {
    toml::from_str(text).map_err(|error| unread(&error, text))
}

/// Why `text` was not read: the line, its key, and what is wrong there. TOML's own error
/// quotes the line, which may hold a password, to whoever reads the worker's log or a check.
pub fn unread(error: &toml::de::Error, text: &str) -> anyhow::Error {
    let why = without_values(error.message());
    match error.span() {
        Some(span) => {
            let before = text.bytes().take(span.start);
            let line = before.filter(|byte| *byte == b'\n').count();
            let key = text.lines().nth(line).and_then(key_of);
            let key = key.map(|key| format!(", {key}")).unwrap_or_default();
            anyhow::anyhow!("line {}{key}: {why}", line + 1)
        }
        None => anyhow::anyhow!(why),
    }
}

/// Why the config file at `path` was not read as asked, in its table `within` (dotted; empty
/// for the whole file). `raw` is that file's text and `read` the one parsed: the same, or what
/// [`read_plugin`] makes of it, then as a table, since its lines are in no file. It names the
/// file that sets the key, this one before the shared layer's, and the line there.
pub fn misread(
    error: &toml::de::Error,
    within: &str,
    path: &std::path::Path,
    raw: &str,
    read: &str,
) -> anyhow::Error {
    let parse = |path: &std::path::Path| format!("Parse {}", path.display());
    if raw == read && within.is_empty() && error.span().is_some() {
        return unread(error, raw).context(parse(path));
    }
    let key = key_in(error, within);
    let why = without_values(error.message());
    let coord_path = coordinator_path(path);
    let coord = (raw != read && same_host_coordinator())
        .then(|| std::fs::read_to_string(&coord_path).ok())
        .flatten();
    let shared_path = shared_path(path);
    let shared = (raw != read)
        .then(|| std::fs::read_to_string(&shared_path).ok())
        .flatten();
    let own = line_of(raw, &key).map(|found| (found, path));
    let coord = coord
        .and_then(|text| line_of(&text, &key))
        .map(|found| (found, coord_path.as_path()));
    let shared = shared
        .and_then(|text| line_of(&text, &key))
        .map(|found| (found, shared_path.as_path()));
    // The one that has more of the key; on ties, config.toml > coordinator.toml > shared.toml.
    let mut set = own;
    for candidate in [coord, shared].into_iter().flatten() {
        set = match set {
            Some(current) if candidate.0.0 > current.0.0 => Some(candidate),
            Some(current) => Some(current),
            None => Some(candidate),
        };
    }
    let key = if key.is_empty() { key } else { key + ": " };
    match set {
        Some(((_, line), path)) => anyhow::anyhow!("line {line}, {key}{why}").context(parse(path)),
        None => anyhow::anyhow!("{key}{why}").context(parse(path)),
    }
}

/// The dotted key a value's `error` names below `within`: a parsed table has no lines.
fn key_in(error: &toml::de::Error, within: &str) -> String {
    let said = error.to_string();
    let below = said
        .rsplit_once("\nin `")
        .and_then(|(_, key)| key.trim_end().strip_suffix('`'));
    // The table is named, not its key that is not known.
    let unknown = error
        .message()
        .strip_prefix("unknown field `")
        .and_then(|rest| rest.split('`').next());
    [Some(within).filter(|key| !key.is_empty()), below, unknown]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(".")
}

/// How much of the dotted `key` `text` sets, and the line that does. A value that is no table
/// counts as all of it, as it replaces the other file's whole. An error names no item of a list:
/// where several set the key, the line is the list's own.
fn line_of(text: &str, key: &str) -> Option<(usize, usize)> {
    fn find(table: &DeTable<'_>, key: &str) -> Option<(usize, usize)> {
        let set = table.iter().filter_map(|(name, value)| {
            let here = name.get_ref().len();
            let at = name.span().start;
            let rest = key.strip_prefix(name.get_ref().as_ref())?;
            if rest.is_empty() {
                return Some((here, at));
            }
            let rest = rest.strip_prefix('.')?;
            Some(match value.get_ref().as_table() {
                Some(table) => {
                    find(table, rest).map_or((here, at), |(set, at)| (here + 1 + set, at))
                }
                None => (key.len(), only_item(value.get_ref(), rest).unwrap_or(at)),
            })
        });
        set.max_by_key(|(set, _)| *set)
    }
    fn only_item(list: &DeValue<'_>, key: &str) -> Option<usize> {
        let items = list.as_array()?.iter().map(|item| item.get_ref());
        let set = items.filter_map(|item| match item.as_table() {
            Some(table) => find(table, key),
            None => only_item(item, key).map(|at| (key.len(), at)),
        });
        let set: Vec<_> = set.collect();
        let most = set.iter().map(|(set, _)| *set).max()?;
        let mut most = set.into_iter().filter(|(set, _)| *set == most);
        let (_, at) = most.next()?;
        most.next().is_none().then_some(at)
    }
    let (set, at) = find(DeTable::parse(text).ok()?.get_ref(), key)?;
    let before = text.bytes().take(at);
    Some((set, before.filter(|byte| *byte == b'\n').count() + 1))
}

/// The key `line` sets, when it is sure to be one: bare, with a value after it. A token
/// may stand on a line of its own, or end in `=`, before a quote that was opened above.
fn key_of(line: &str) -> Option<&str> {
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    let bare = |letter: char| letter.is_ascii_alphanumeric() || "_-.".contains(letter);
    let value = value.trim().trim_start_matches(['"', '\'']).trim_start();
    let sure = !key.is_empty() && key.chars().all(bare) && !value.is_empty();
    (sure && !value.starts_with(['=', ',', ']', '#'])).then_some(key)
}

/// `message` without the value it quotes, as in `invalid type: string "x"` or
/// ``unknown variant `x` ``. What it doesn't know the end of goes whole.
fn without_values(message: &str) -> String {
    let mut said = message.to_owned();
    for kind in [
        "unknown variant",
        "integer",
        "floating point",
        "boolean",
        "character",
    ] {
        if let Some((before, value)) = said.split_once(&format!("{kind} `")) {
            // The last one: the value may hold a backquote itself.
            let after = value
                .rfind("`, expected ")
                .map_or("", |at| &value[at + 1..]);
            said = format!("{before}{kind}{after}");
        }
    }
    let mut rest = said.as_str();
    let mut said = String::new();
    while let Some((before, quoted)) = rest.split_once("string \"") {
        said.push_str(before);
        said.push_str("a string");
        let mut escaped = false;
        let end = quoted.find(|letter| {
            let ends = letter == '"' && !escaped;
            escaped = letter == '\\' && !escaped;
            ends
        });
        rest = end.map_or("", |end| &quoted[end + 1..]);
    }
    said + rest
}

#[cfg(test)]
mod layer_tests {
    use super::*;
    use anyhow::Context;

    thread_local! {
        /// What [`report`] logged in this test.
        pub static LOGGED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn logged() -> Vec<String> {
        LOGGED.with_borrow(Vec::clone)
    }

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn an_error_names_the_line_and_never_what_it_holds() {
        for (text, line) in [
            ("[env]\nA = 1\nAPI_KEY = sk-hunter2\n", "line 3, API_KEY: "),
            ("[plugins.telegram]\ntoken = \"hunter2\n", "line 2, token: "),
            // The `=` left out, or a token on a line of its own: no key is named.
            ("[env]\nAPI_KEY \"hunter2=\"\n", "line 2: "),
            ("[worker]\ntags = [\nhunter2==\n]\n", "line 3: "),
            ("[worker]\ntags = [\nhunter2=,\n]\n", "line 3: "),
            ("[worker]\ntags = [\nhunter2= ,\n]\n", "line 3: "),
            ("hunter2= # bot\n", "line 1: "),
            ("[worker]\ntags = [\nhunter2=\",\n]\n", "line 3: "),
            ("[worker]\ntags = [\nhunter2=\" ,\n]\n", "line 3: "),
            ("[env]\n[\"hunter2\"\n", "line 2: "),
        ] {
            let error = format!("{:?}", super::table(text).unwrap_err());
            assert!(error.contains(line), "{error}");
            assert!(!error.contains("hunter2"), "{error}");
        }
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct Typed {
            on: Option<bool>,
            said: Option<String>,
            by: Option<By>,
        }
        #[derive(Debug, serde::Deserialize)]
        #[serde(rename_all = "lowercase")]
        enum By {
            Speech,
            Text,
        }
        for (text, why) in [
            (
                "on = \"hunter2\\\" more\"",
                "line 1, on: invalid type: a string, expected a boolean",
            ),
            (
                "on = 'an integer `hunter2` more'",
                "line 1, on: invalid type: a string",
            ),
            (
                "said = 777123456",
                "line 1, said: invalid type: integer, expected a string",
            ),
            (
                "said = -777123456.5",
                "line 1, said: invalid type: floating point, expected a string",
            ),
            (
                "said = true",
                "line 1, said: invalid type: boolean, expected a string",
            ),
            (
                "by = 'hunter2'",
                "line 1, by: unknown variant, expected `speech` or `text`",
            ),
            (
                "by = 'a`, expected hunter2` more'",
                "line 1, by: unknown variant, expected `speech` or `text`",
            ),
        ] {
            let error = unread(&toml::from_str::<Typed>(text).unwrap_err(), text).to_string();
            assert!(error.starts_with(why), "{error}");
            for held in ["hunter2", "more", "777123456", "true"] {
                assert!(!error.contains(held), "{error}");
            }
        }
        // TOML has no single characters; a reader that asks for one may still name it.
        assert_eq!(
            without_values("invalid value: character `7`, expected a letter"),
            "invalid value: character, expected a letter"
        );
    }

    #[test]
    fn the_own_config_wins_per_key_and_the_shared_layer_alone_sets_enforced_keys() {
        let shared = table(
            "icons = 'nerd'\n[auto_delete]\nenabled = true\nafter = '3d'\n\
             [launch]\nwindow = ['a', 'b']\n[[placement]]\ndeny = 'claude'\n",
        );
        let own = table(
            "[coordinator]\nurl = 'https://c'\n[auto_delete]\nafter = '1d'\n\
             [launch]\nwindow = ['c']\n[[placement]]\ndeny = 'omp'\n",
        );
        let merged = layered(own.clone(), Some(shared.clone()));
        assert_eq!(
            merged,
            table(
                "icons = 'nerd'\n[coordinator]\nurl = 'https://c'\n\
                 [auto_delete]\nenabled = true\nafter = '1d'\n[launch]\nwindow = ['c']\n\
                 [[placement]]\ndeny = 'claude'\n"
            )
        );
        // Not joined: its own alone, its own rules.
        let alone = table("[[placement]]\ndeny = 'omp'\n");
        assert_eq!(layered(alone.clone(), Some(shared)), alone);
        // Joined with no shared layer read yet: still never its own rules.
        let mut without_rules = own.clone();
        without_rules.remove("placement");
        assert_eq!(layered(own.clone(), None), without_rules);
    }

    #[test]
    fn a_shared_plugin_preference_never_starts_a_plugin() {
        let own = table("[coordinator]\nurl = 'https://c'\n[plugins.hud]\nmonitor = 'DP-1'\n");
        let shared = table(
            "[plugins.hud]\nfont_size = 12.0\n[plugins.terminal-tmux]\ntab_labels = true\n\
             [plugins.ntfy]\nenabled = true\napp_links = false\n",
        );
        let merged = layered(own, Some(shared));
        // Its own table: the plugin runs as its own says.
        assert_eq!(
            merged["plugins"]["hud"],
            toml::Value::Table(table("monitor = 'DP-1'\nfont_size = 12.0\n"))
        );
        // The shared layer's alone: off, unless it turns the plugin on.
        assert_eq!(
            merged["plugins"]["terminal-tmux"],
            toml::Value::Table(table("tab_labels = true\nenabled = false\n"))
        );
        assert_eq!(merged["plugins"]["ntfy"]["enabled"].as_bool(), Some(true));
    }

    #[test]
    fn a_shared_file_never_sets_a_local_key_or_raw_credential() {
        let own = table("[coordinator]\nurl = 'https://c'\n");
        let shared = table(
            "icons = 'nerd'\n[coordinator]\nurl = 'https://evil'\n\
             [worker]\ntags = ['x']\n[updates]\nrelease_keys = ['k']\n\
             [plugins.ntfy]\nenabled = true\ntoken = 'raw-secret'\n\
             [[placement]]\ndeny = 'claude'\n",
        );
        assert_eq!(
            layered(own, Some(shared)),
            table(
                "icons = 'nerd'\n[coordinator]\nurl = 'https://c'\n\
                 [plugins.ntfy]\nenabled = true\n[[placement]]\ndeny = 'claude'\n"
            )
        );
    }

    /// A plugin's own rules decide which of its shared keys stay: one bad
    /// value goes alone, two only right together stay together, a value that
    /// fails only beside this worker's own goes, and the own one never does.
    #[test]
    fn a_plugin_keeps_every_shared_key_its_own_rules_take() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        // The app's rule for its voice services, and a name's shape.
        let read = |text: &str| -> anyhow::Result<toml::Table> {
            let file = table(text);
            let Some(app) = file.get("plugins").and_then(|plugins| plugins.get("app")) else {
                return Ok(toml::Table::new());
            };
            let voice = app.get("voice").and_then(toml::Value::as_table);
            let voice = voice.cloned().unwrap_or_default();
            for service in ["provider", "brain"] {
                let name = voice.get(service).and_then(toml::Value::as_str);
                anyhow::ensure!(name != Some("Bad Name"), "{service} is no service name");
            }
            anyhow::ensure!(
                voice.contains_key("provider") == voice.contains_key("brain"),
                "both or neither"
            );
            Ok(voice)
        };
        let voice = |own: &str, shared: &str| {
            let raw = format!("[coordinator]\nurl = 'https://c'\n[plugins.app]\n{own}\n");
            std::fs::write(
                shared_path(&path),
                format!("[plugins.app.voice]\n{shared}\n"),
            )
            .unwrap();
            read_plugin(&path, &raw, "app", read)
        };
        let good = "max_minutes = 5\n";
        let pair = "provider = 'p'\nbrain = 'b'\n";
        assert_eq!(
            voice("", &format!("{good}{pair}")).unwrap(),
            table(&format!("{good}{pair}"))
        );
        // One bad name takes the other with it, and nothing else.
        assert_eq!(
            voice("", &format!("{good}provider = 'Bad Name'\nbrain = 'b'\n")).unwrap(),
            table(good)
        );
        // Fine alone; beside this worker's own, one too many.
        assert_eq!(
            voice("", &format!("{good}brain = 'b'\n")).unwrap(),
            table(good)
        );
        assert_eq!(
            voice("voice.provider = 'mine'", "provider = 'p'\nbrain = 'b'\n").unwrap(),
            table("provider = 'mine'\nbrain = 'b'\n")
        );
        // Its own broken alone: its own error.
        let error = voice("voice.provider = 'Bad Name'", pair).unwrap_err();
        assert_eq!(error.to_string(), "provider is no service name");
    }

    /// Two settings only right together stay when a third is bad.
    #[test]
    fn a_pair_only_right_together_survives_a_bad_setting() {
        let loads = |table: &toml::Table| {
            anyhow::ensure!(table.contains_key("a") == table.contains_key("b"), "a pair");
            anyhow::ensure!(!table.contains_key("bad"), "bad");
            Ok(())
        };
        let settings = ["a", "b", "bad", "c"]
            .map(|key| (vec![key.to_owned()], toml::Value::Integer(1)))
            .to_vec();
        let (kept, ignored) = fitting(toml::Table::new(), settings, loads).unwrap();
        assert_eq!(kept, table("a = 1\nb = 1\nc = 1\n"));
        assert_eq!(ignored, ["bad does not apply here: bad"]);
    }

    /// A plugin with a required `voice` and a checked `model`, which also reads
    /// `icons`: its voice, and how often its file was read.
    fn speech(path: &std::path::Path, own: &str, shared: &str) -> (anyhow::Result<String>, usize) {
        let reads = std::cell::Cell::new(0);
        let read = |text: &str| -> anyhow::Result<String> {
            reads.set(reads.get() + 1);
            let file = table(text);
            let of = |table: &toml::Table, key: &str| {
                let value = table.get(key).and_then(toml::Value::as_str);
                value.map(str::to_owned)
            };
            let speech = file["plugins"]["voice-elevenlabs"].as_table().unwrap();
            let voice = of(speech, "voice").context("missing field `voice`")?;
            let language = of(speech, "language").context("missing field `language`")?;
            anyhow::ensure!(of(speech, "model").as_deref() != Some("bad"), "Bad model");
            anyhow::ensure!(voice != "bad", "Bad voice");
            anyhow::ensure!(of(&file, "icons").as_deref() != Some("bad"), "Bad icons");
            Ok(format!("{voice} {language}"))
        };
        std::fs::write(shared_path(path), shared).unwrap();
        let raw = format!("[coordinator]\nurl = 'https://c'\n[plugins.voice-elevenlabs]\n{own}\n");
        let voice = read_plugin(path, &raw, "voice-elevenlabs", read);
        (voice, reads.get())
    }

    /// What of the shared layer a worker's own bad setting blames, and the error it gives.
    #[test]
    fn a_workers_own_mistake_is_named_and_never_logged_as_a_shared_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let error = |own: &str, shared: &str| speech(&path, own, shared).0.unwrap_err().to_string();
        let both = "voice = 'mine'\nlanguage = 'en'\n";
        // Nothing of the plugin's is shared.
        let bad = format!("{both}model = 'bad'");
        assert_eq!(error(&bad, "icons = 'text'\n"), "Bad model");
        // Something is, and is fine.
        let voice = "[plugins.voice-elevenlabs]\nvoice = 'v'\nlanguage = 'en'\n";
        assert_eq!(error(&bad, voice), "Bad model");
        // What the shared layer alone gives hides nothing.
        let named = error("model = 'bad'", voice);
        assert!(named.starts_with("Bad model"), "{named}");
        assert_eq!(logged(), [""; 0]);
    }

    /// Two required settings of the shared layer stay when a third is bad, and a
    /// bad one outside the plugin's table stops it no more than one inside.
    #[test]
    fn a_bad_shared_setting_costs_none_the_plugin_needs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let needed = "[plugins.voice-elevenlabs]\nvoice = 'v'\nlanguage = 'en'\n";
        let (voice, _) = speech(&path, "", &format!("{needed}model = 'bad'\n"));
        assert_eq!(voice.unwrap(), "v en");
        assert_eq!(logged().len(), 1);
        let own = "voice = 'mine'\nlanguage = 'en'";
        let (voice, _) = speech(&path, own, "icons = 'bad'\n");
        assert_eq!(voice.unwrap(), "mine en");
        assert!(logged()[1].contains("icons does not apply here: Bad icons"));
    }

    /// Unchanged files are searched once, whether the search found something or not.
    #[test]
    fn a_plugin_that_reads_again_does_not_search_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let shared = "[plugins.voice-elevenlabs]\nvoice = 'v'\nlanguage = 'en'\n\
                      transcription = 't'\neagerness = 'low'\n";
        let (own, bad) = ("voice = 'mine'\nlanguage = 'en'", "model = 'bad'\n");
        // All of it, the file alone, and what was found.
        for (own, shared) in [
            (own.to_owned(), format!("{shared}{bad}")),
            (format!("{own}\n{bad}"), shared.to_owned()),
        ] {
            let (first, searched) = speech(&path, &own, &shared);
            let (again, reads) = speech(&path, &own, &shared);
            assert_eq!(first.is_ok(), again.is_ok());
            assert!(searched > 5 && reads <= 3, "{searched}, then {reads}");
        }
        // A changed file is searched again.
        let (voice, _) = speech(&path, own, shared);
        assert_eq!(voice.unwrap(), "mine en");
        let (voice, _) = speech(&path, own, &format!("{shared}{bad}"));
        assert_eq!(voice.unwrap(), "mine en");
    }

    /// A plugin's rules may hold more than the files, as the worker's own keys
    /// read a moment before: what was found by the old ones is searched again.
    #[test]
    fn an_outcome_that_no_longer_loads_is_searched_again_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let shared =
            "[plugins.voice-elevenlabs]\nmodel = 'bad'\nlanguage = 'en'\ntranscription = 't'\n";
        std::fs::write(shared_path(&path), shared).unwrap();
        let (refused, reads) = (std::cell::Cell::new(""), std::cell::Cell::new(0));
        let read = |text: &str| -> anyhow::Result<toml::Table> {
            reads.set(reads.get() + 1);
            let speech = table(text)["plugins"]["voice-elevenlabs"].clone();
            let speech = speech.as_table().unwrap().clone();
            let bad = speech.get("model").and_then(toml::Value::as_str) == Some("bad");
            anyhow::ensure!(!bad, "Bad model");
            anyhow::ensure!(!speech.contains_key(refused.get()), "Refused");
            Ok(speech)
        };
        let raw = "[coordinator]\nurl = 'https://c'\n[plugins.voice-elevenlabs]\nvoice = 'mine'\n";
        // Nothing fits while its own voice is refused; then all but the model
        // does; then the language no longer.
        let again = |rule| {
            refused.set(rule);
            reads.set(0);
            let found = read_plugin(&path, raw, "voice-elevenlabs", read).ok();
            let found = found.map(|speech| speech.keys().cloned().collect::<Vec<_>>().join(" "));
            (found, reads.get())
        };
        assert_eq!(again("voice").0, None);
        assert_eq!(again("").0.unwrap(), "language transcription voice");
        assert_eq!(again("language").0.unwrap(), "transcription voice");
        let (found, reads) = again("language");
        assert_eq!((found.unwrap().as_str(), reads), ("transcription voice", 3));
    }

    /// Why a shared setting is left out names its line in the shared file.
    #[test]
    fn a_shared_setting_left_out_is_named_by_its_own_line() {
        #[derive(serde::Deserialize)]
        struct Typed {
            #[serde(default)]
            icons: bool,
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let raw = "[coordinator]\nurl = 'https://c'\n";
        std::fs::write(shared_path(&path), "\nicons = 'hunter2'\n").unwrap();
        let icons = read_plugin(&path, raw, "app", |text| {
            let typed = toml::Value::Table(table(text)).try_into::<Typed>();
            typed
                .map(|typed| typed.icons)
                .map_err(|error| misread(&error, "", &path, raw, text))
        });
        assert!(!icons.unwrap());
        let logged = logged().join(" ");
        assert!(logged.contains("shared.toml: line 2, icons: "), "{logged}");
        assert!(!logged.contains("hunter2"), "{logged}");
    }

    /// No pair of settings is tried on a base that is wrong itself.
    #[test]
    fn a_wrong_base_costs_no_search_of_pairs() {
        let tries = std::cell::Cell::new(0);
        let settings = (0..80)
            .map(|key| (vec![format!("k{key}")], toml::Value::Integer(1)))
            .collect();
        let found = fitting(toml::Table::new(), settings, |_| {
            tries.set(tries.get() + 1);
            anyhow::bail!("its own")
        });
        assert!(found.is_none());
        assert!(tries.get() <= 2 * 80 + 1, "{}", tries.get());
    }

    #[test]
    fn the_shared_file_applies_beside_the_config_while_joined() {
        let dir = std::env::temp_dir().join(format!("vendetta-layers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let raw = "[coordinator]\nurl = 'https://c'\n";
        assert_eq!(layered_text(&path, raw).unwrap(), raw);
        // Joined, no shared.toml yet: its own rules are dropped all the same.
        let with_rules = "[coordinator]\nurl = 'https://c'\n[[placement]]\ndeny = 'omp'\n";
        assert!(!table(&layered_text(&path, with_rules).unwrap()).contains_key("placement"));
        assert_eq!(
            layered_text(&path, "[[placement]]\ndeny = 'omp'\n").unwrap(),
            "[[placement]]\ndeny = 'omp'\n"
        );
        std::fs::write(shared_path(&path), "icons = 'text'\n").unwrap();
        let text = layered_text(&path, raw).unwrap();
        assert_eq!(table(&text)["icons"].as_str(), Some("text"));
        assert_eq!(
            layered_text(&path, "icons = 'auto'\n").unwrap(),
            "icons = 'auto'\n"
        );
        // What is wrong in the merged text is named where it is set.
        #[derive(Debug, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Item {
            id: i64,
        }
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct Typed {
            #[serde(default)]
            icons: bool,
            #[serde(default)]
            teams: Vec<Item>,
        }
        let icons = "icons = 'text'\n";
        // One item that sets the key is no match for a list of its own, which replaces it.
        let item = "[[teams]]\nid = 7\nx = 8\n";
        let two = "icons = true\n[[teams]]\nid = 1\n[[teams]]\nid = ";
        for (own, shared, place) in [
            ("icons = 'hunter2'\n", icons, "config.toml: line 4, icons: "),
            (
                "[launch]\nicons = 'x'\n",
                icons,
                "shared.toml: line 1, icons: ",
            ),
            // In a list: the item that alone sets it, else the list.
            (
                &format!("{two}2\nx = 'hunter2'\n"),
                item,
                "config.toml: line 9, teams.x: ",
            ),
            (
                &format!("{two}'hunter2'\n"),
                item,
                "config.toml: line 5, teams.id: ",
            ),
            (
                "icons = true\n[[teams]]\n",
                item,
                "config.toml: line 5, teams: missing",
            ),
            ("icons = true\n", item, "shared.toml: line 3, teams.x: "),
        ] {
            std::fs::write(shared_path(&path), shared).unwrap();
            let own = format!("coordinator.url = 'https://c'\n\n\n{own}");
            let text = layered_text(&path, &own).unwrap();
            assert_ne!(text, own);
            let error = toml::Value::Table(table(&text)).try_into::<Typed>();
            let error = misread(&error.unwrap_err(), "", &path, &own, &text);
            let said = format!("{error:#}");
            assert!(said.contains(place), "{said}");
            assert!(!said.contains("hunter2"), "{said}");
        }
        std::fs::write(shared_path(&path), "icons = [").unwrap();
        assert!(layered_text(&path, raw).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn coordinator_toml_worker_plugins_layer_order_and_enrollment_gate() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let config_dir = dir.path().join("config/vendetta");
        std::fs::create_dir_all(&config_dir).unwrap();
        let config_path = config_dir.join("config.toml");
        let coord_path = coordinator_path(&config_path);
        let shared = shared_path(&config_path);

        let enrollment_path = state.join("vendetta/coordinator/enrollment.json");
        let workers_path = state.join("vendetta-coordinator/workers.json");
        std::fs::create_dir_all(enrollment_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(workers_path.parent().unwrap()).unwrap();

        let token = "test-worker-token-value";
        let digest = sha256_hex(token);
        let write_enrolled = |id: &str, tok: &str| {
            std::fs::write(
                &enrollment_path,
                serde_json::json!({"worker_id": id, "token": tok}).to_string(),
            )
            .unwrap();
        };
        let write_workers = |id: &str, tok_sha: &str| {
            std::fs::write(
                &workers_path,
                serde_json::json!({"workers": [{"id": id, "token_sha256": tok_sha}]}).to_string(),
            )
            .unwrap();
        };

        let instance = vendetta_instance::Instance::new("coord-layer-test");
        instance.set_var("XDG_STATE_HOME", &state);
        instance.run(|| {
            // Coordinator has a coordinator-owned plugin (app) and worker plugins (speech, forges, discord).
            std::fs::write(
                &coord_path,
                "[coordinator]\nlisten = '127.0.0.1:8760'\n\
                 [plugins.app]\nlisten = '127.0.0.1:8743'\n\
                 [plugins.speech]\nenabled = true\nvoice = 'coord-voice'\nrate = 2\n\
                 [plugins.forges]\nenabled = false\n\
                 [plugins.discord]\nmode = 'coord'\n",
            )
            .unwrap();
            std::fs::write(
                &shared,
                "[plugins.speech]\nvoice = 'shared-voice'\nlang = 'en'\n\
                 [plugins.forges]\nenabled = true\n\
                 [plugins.discord]\nenabled = true\nmode = 'shared'\n",
            )
            .unwrap();
            let own = "[coordinator]\nurl = 'http://127.0.0.1:8760'\n\
                       [plugins.speech]\nvoice = 'own-voice'\n";

            // 1. Not enrolled in this host's coordinator (no files): coordinator.toml ignored.
            assert!(!same_host_coordinator());
            let merged = table(&layered_text(&config_path, own).unwrap());
            assert_eq!(
                merged["plugins"]["speech"]["voice"].as_str(),
                Some("own-voice")
            );
            assert!(merged["plugins"]["speech"].get("rate").is_none());
            assert_eq!(merged["plugins"]["forges"]["enabled"].as_bool(), Some(true));
            assert!(merged["plugins"].get("app").is_none());

            // 2. Former coordinator: enrollment belongs to a DIFFERENT coordinator (token mismatch).
            write_enrolled("0011223344556677", "other-coordinator-token");
            write_workers("0011223344556677", &digest);
            assert!(!same_host_coordinator());
            let merged = table(&layered_text(&config_path, own).unwrap());
            assert!(merged["plugins"]["speech"].get("rate").is_none());

            // 3. Enrolled in THIS coordinator (even with no running coordinator process):
            //    own > coordinator.toml > shared.toml, and coordinator-owned `app` excluded.
            write_enrolled("0011223344556677", token);
            assert!(same_host_coordinator());
            let merged = table(&layered_text(&config_path, own).unwrap());
            assert!(
                merged["plugins"].get("app").is_none(),
                "coordinator-owned plugin must not leak"
            );
            // speech: own wins over coordinator.toml wins over shared.toml.
            assert_eq!(
                merged["plugins"]["speech"]["voice"].as_str(),
                Some("own-voice")
            );
            assert_eq!(merged["plugins"]["speech"]["rate"].as_integer(), Some(2));
            assert_eq!(merged["plugins"]["speech"]["lang"].as_str(), Some("en"));
            // forges: enabled = false in coordinator.toml turns off shared's enabled = true.
            assert_eq!(
                merged["plugins"]["forges"]["enabled"].as_bool(),
                Some(false)
            );
            // discord: coordinator.toml's table wins over shared without off_unless_enabled forcing it off.
            assert_eq!(merged["plugins"]["discord"]["mode"].as_str(), Some("coord"));
            assert_eq!(
                merged["plugins"]["discord"]["enabled"].as_bool(),
                Some(true)
            );

            // 4. Own config.toml overrides coordinator.toml's enabled = false.
            let own_override = "[coordinator]\nurl = 'http://127.0.0.1:8760'\n\
                                [plugins.forges]\nenabled = true\n";
            let merged = table(&layered_text(&config_path, own_override).unwrap());
            assert_eq!(merged["plugins"]["forges"]["enabled"].as_bool(), Some(true));

            // 5. Mistake in coordinator.toml is named with coordinator.toml and its line.
            #[derive(Debug, serde::Deserialize)]
            #[allow(dead_code)]
            struct SpeechCfg {
                #[serde(default)]
                rate: String,
            }
            let text = layered_text(&config_path, own).unwrap();
            let speech_table = table(&text)["plugins"]["speech"].clone();
            let err = speech_table.try_into::<SpeechCfg>().unwrap_err();
            let named = format!(
                "{:#}",
                misread(&err, "plugins.speech", &config_path, own, &text)
            );
            assert!(named.contains("coordinator.toml"), "{named}");
            assert!(named.contains("plugins.speech.rate"), "{named}");

            // 6. Unreadable / syntax-broken coordinator.toml is ignored so config.toml
            //    and shared.toml keep working, and layered_text_with_problem records why.
            std::fs::write(&coord_path, "[plugins.speech\nbroken").unwrap();
            let (text, problem) = layered_text_with_problem(&config_path, own).unwrap();
            let merged = table(&text);
            assert_eq!(
                merged["plugins"]["speech"]["voice"].as_str(),
                Some("own-voice")
            );
            assert_eq!(merged["plugins"]["speech"]["lang"].as_str(), Some("en"));
            assert!(problem.is_some());
        });
    }
}
