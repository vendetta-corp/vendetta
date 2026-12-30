//! Status records: what harnesses' hooks, watches, and native bridges write,
//! read on every scan, and the install command of the harnesses in this
//! process.

use crate::agents::discovery::State;
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Mutex, mpsc},
};
use vendetta_base::harnesses as registry;
use vendetta_harness::{status::HookRecord, wire::Process};

pub fn directory() -> PathBuf {
    vendetta_protocol_rt::state_directory()
}

/// Every folder of status records: hooks' in the state root, native
/// bridges' in memory ([`vendetta_protocol_rt::records_directory`]); one where
/// they are the same.
pub fn directories() -> Vec<PathBuf> {
    let mut directories = vec![directory()];
    let records = vendetta_protocol_rt::records_directory();
    if !directories.contains(&records) {
        directories.push(records);
    }
    directories
}

/// Each live agent's status records, by pid. Observer hook records newer
/// than the history last saw go to the history too, an exited agent's last
/// ones among them.
pub(super) fn load() -> HashMap<u32, Vec<HookRecord>> {
    // Only the worker keeps the history; a command that lists agents reads it.
    let worker = vendetta_base::in_worker();
    let (agents, observed) = load_from(
        &directory(),
        &vendetta_protocol_rt::records_directory(),
        worker,
    );
    if worker {
        journal(observed);
        crate::agents::native::forward_failures();
        crate::terminals::headless::tend();
    }
    agents
}

/// The observer hook records in `hooks_dir` and native bridge records in
/// `native_dir` by pid, and the observer hook records among them. With
/// `clear`, an exited agent's records go once read, its observer records among
/// those journaled: it may have exited before any scan.
fn load_from(
    hooks_dir: &std::path::Path,
    native_dir: &std::path::Path,
    clear: bool,
) -> (HashMap<u32, Vec<HookRecord>>, Vec<HookRecord>) {
    // A record renamed over during the listing is still read by its path:
    // missing it would drop a live native-bridged agent's session for that scan.
    let json = |path: &std::path::Path| path.extension().is_some_and(|s| s == "json");
    let native_paths = vendetta_base::listing::list(native_dir, json)
        .unwrap_or_default()
        .into_iter()
        .map(|(path, _)| (path, true));
    let hook_paths = (hooks_dir != native_dir)
        .then(|| vendetta_base::listing::list(hooks_dir, json).unwrap_or_default())
        .into_iter()
        .flatten()
        .map(|(path, _)| (path, false));
    load_paths(native_paths.chain(hook_paths), clear)
}

fn load_paths(
    paths: impl Iterator<Item = (PathBuf, bool)>,
    clear: bool,
) -> (HashMap<u32, Vec<HookRecord>>, Vec<HookRecord>) {
    let mut hooks: HashMap<u32, Vec<HookRecord>> = HashMap::new();
    let mut observed = Vec::new();
    let mut native: HashMap<(u32, String), (HookRecord, bool)> = HashMap::new();
    for (path, native_folder) in paths {
        let Some(hook) = shown_record(&path) else {
            continue;
        };
        // Only absence proves death: permissions and transient read failures
        // must never remove the last known status of a live agent.
        let bridged = native_folder
            .then(|| crate::agents::native::record_fresh(&path, &hook))
            .flatten();
        if !vendetta_protocol_rt::process::alive(hook.pid) {
            if clear {
                if bridged.is_none()
                    && !hook.shared
                    && !registry::capabilities(&hook.provider).has_mod
                {
                    observed.push(hook);
                }
                let _ = fs::remove_file(path);
            }
            continue;
        }
        if let Some(fresh) = bridged {
            let key = (hook.pid, hook.process_start.clone());
            // A new helper reads unknown until its Mod reports: the state a
            // replaced one left, fresh, stands meanwhile.
            let rank = |hook: &HookRecord, fresh: bool| {
                (fresh, hook.state != State::Unknown, hook.heartbeat_ms)
            };
            if native
                .get(&key)
                .is_none_or(|(previous, was_fresh)| rank(&hook, fresh) > rank(previous, *was_fresh))
            {
                native.insert(key, (hook, fresh));
            }
            continue;
        }
        // A harness with the Mod reports only through its native bridge.
        if registry::capabilities(&hook.provider).has_mod {
            continue;
        }
        // Of the client that shows it, once that is known ([`shown`]).
        if !hook.shared {
            observed.push(hook.clone());
        }
        hooks.entry(hook.pid).or_default().push(hook);
    }
    super::servers::listed();
    for ((pid, _), (mut hook, fresh)) in native {
        let records = hooks.entry(pid).or_default();
        if !fresh {
            hook.state = State::Unknown;
            hook.activity = None;
            hook.question_pending = None;
            hook.detail = "Its native integration is unavailable".into();
            hook.policy_wait = false;
            hook.compacting_ms = None;
            hook.stale = true;
        }
        // Its keeper speaks for it alone, whatever hooks run in it too.
        if hook.headless {
            records.retain(|record| record.shared);
        }
        records.push(hook);
    }
    (hooks, observed)
}

/// How long a record of a conversation a shared server runs is kept once no
/// client shows it: the server may run for weeks.
const SHARED_KEPT_MS: i64 = 24 * 60 * 60 * 1000;

/// `adopted` are the records servers keep of the conversations their clients
/// show, each as that client's own: they go to the history as an agent's do.
/// Among all `records`, a server's that no client showed for a day goes.
pub(super) fn shown(records: &HashMap<u32, Vec<HookRecord>>, adopted: Vec<HookRecord>) {
    if !vendetta_base::in_worker() {
        return;
    }
    let old = chrono::Utc::now().timestamp_millis() - SHARED_KEPT_MS;
    let left = |record: &&HookRecord| {
        record.shared
            && record.updated_ms < old
            && !adopted
                .iter()
                .any(|shown| shown.session_id == record.session_id)
    };
    for record in records.values().flatten().filter(left) {
        let _ = fs::remove_file(record.file(&directory()));
    }
    if !adopted.is_empty() {
        journal(adopted);
    }
}

/// Removes the status record in `directory` of the conversation `left`, which its
/// running process left.
pub(super) fn forget(directory: &std::path::Path, left: &vendetta_protocol::history::Entry) {
    let path = directory.join(format!("{}-{}.json", left.pid, left.session_id));
    if parsed(&path).is_some_and(|record| {
        !record.shared
            && record.provider == left.provider
            && record.pid == left.pid
            && record.process_start == left.process_start
            && record.session_id == left.session_id
            // A later one is of its return, which the history has yet to hear.
            && record.updated_ms <= left.updated_ms
    }) {
        let _ = fs::remove_file(path);
    }
}

/// The running agents' own records of conversation `session_id`; none that a
/// shared server keeps, which says nothing of who shows it.
pub(super) fn of_conversation(session_id: &str) -> Vec<HookRecord> {
    let end = format!("-{session_id}.json");
    let named = |path: &std::path::Path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(&end))
    };
    vendetta_base::listing::list(&directory(), named)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(path, _)| shown_record(&path))
        .filter(|hook| {
            !hook.shared
                && hook.session_id == session_id
                && vendetta_protocol_rt::process::process_start(hook.pid) == hook.process_start
        })
        .collect()
}

/// The record at `path` as shown: background work keeps a finished turn
/// working, whichever harness reports it, but for a shell that serves.
fn shown_record(path: &std::path::Path) -> Option<HookRecord> {
    let mut record = parsed(path)?;
    super::servers::judge(&mut record);
    Some(record.background_shown())
}

/// The sessions the process's own status records are of, a native one's
/// first among them.
pub(super) fn sessions_of(
    provider: &str,
    pid: u32,
    process_start: &str,
) -> std::collections::BTreeSet<String> {
    let own = pid.to_string();
    let named = |path: &std::path::Path| {
        path.extension()
            .is_some_and(|extension| extension == "json")
            && path
                .file_stem()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.split('-').next() == Some(own.as_str()))
    };
    directories()
        .iter()
        .flat_map(|directory| vendetta_base::listing::list(directory, named).unwrap_or_default())
        .filter_map(|(path, _)| parsed(&path))
        .filter(|hook| {
            !hook.shared
                && hook.provider == provider
                && hook.pid == pid
                && hook.process_start == process_start
                && !hook.session_id.is_empty()
        })
        .map(|hook| hook.session_id)
        .chain(vendetta_harness::native::sessions_of(
            &vendetta_protocol_rt::records_directory(),
            provider,
            pid,
            process_start,
        ))
        .collect()
}

/// The conversation that running agent `client` of harness `provider` last
/// recorded it shows, empty while it shows none; None with no record yet.
pub(super) fn shown_by(provider: &str, client: &Process) -> Option<String> {
    let own = format!("{}-", client.pid);
    let named = |path: &std::path::Path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(&own))
    };
    vendetta_base::listing::list(&directory(), named)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(path, _)| parsed(&path))
        .filter(|hook| {
            !hook.shared
                && hook.provider == provider
                && hook.pid == client.pid
                && hook.process_start == client.start
        })
        .max_by_key(|hook| hook.updated_ms)
        .map(|hook| hook.session_id)
}

/// The record at `path`, parsed again only once the file is rewritten: by
/// its inode, size, and modification time. Most JSON files in the state
/// directory are not records, and each listing reads every one.
fn parsed(path: &std::path::Path) -> Option<HookRecord> {
    use std::os::unix::fs::MetadataExt;
    type Stamp = (u64, u64, i64, i64);
    type Parsed = HashMap<PathBuf, (Stamp, Option<HookRecord>)>;
    vendetta_instance::instance_local! {
        static PARSED: Mutex<Option<Parsed>> = Mutex::new(None);
    }
    let meta = fs::metadata(path).ok()?;
    let stamp = (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
    let mut cache = PARSED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((known, record)) = cache.get(path)
        && *known == stamp
    {
        return record.clone();
    }
    let record = fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<HookRecord>(&raw).ok());
    // Bounded: a path no longer listed goes once the cache outgrows the folder.
    if cache.len() > 4096 {
        cache.retain(|path, _| path.exists());
    }
    cache.insert(path.to_owned(), (stamp, record.clone()));
    record
}

/// An agent's pid, start, and conversation.
type JournalKey = (u32, String, String);

/// The records newer than the last `journaled` for their agent and
/// conversation, now taken as journaled, each with whether it is the first
/// of its conversation this process saw.
fn unjournaled(
    journaled: &mut HashMap<JournalKey, i64>,
    observed: Vec<HookRecord>,
) -> Vec<(HookRecord, bool)> {
    observed
        .into_iter()
        .filter_map(|record| {
            let key = (
                record.pid,
                record.process_start.clone(),
                record.session_id.clone(),
            );
            let last = journaled.get(&key).copied();
            if last.is_some_and(|updated| updated >= record.updated_ms) {
                return None;
            }
            journaled.insert(key, record.updated_ms);
            Some((record, last.is_none()))
        })
        .collect()
}

/// Sends the history each observer hook record it has not seen: an agent's
/// first, and each later one whose observed state changed. A thread of its
/// own writes them, since one may ask the agent's host where it is shown.
fn journal(observed: Vec<HookRecord>) {
    vendetta_instance::instance_local! {
        static JOURNALED: Mutex<Option<HashMap<JournalKey, i64>>> = Mutex::new(None);
    }
    vendetta_instance::instance_local! {
        static WRITER: Mutex<Option<mpsc::SyncSender<(HookRecord, bool)>>> = Mutex::new(None);
    }
    let fresh = {
        let mut journaled = JOURNALED.lock().unwrap();
        let journaled = journaled.get_or_insert_with(HashMap::new);
        let fresh = unjournaled(journaled, observed);
        journaled.retain(|(pid, start, _), _| !crate::agents::history::process_exited(*pid, start));
        fresh
    };
    if fresh.is_empty() {
        return;
    }
    let mut writer = WRITER.lock().unwrap();
    let sender = writer.get_or_insert_with(|| {
        let (sender, records) = mpsc::sync_channel::<(HookRecord, bool)>(256);
        let _ = vendetta_instance::Builder::new()
            .name("hook-history".into())
            .spawn(move || {
                for (record, first) in records {
                    // The first record of a conversation after a restart is
                    // most often what the history already holds.
                    if first && crate::agents::history::hook_journaled(&record) {
                        continue;
                    }
                    if let Err(error) = crate::agents::history::record_hook(&record) {
                        eprintln!("History of hook record: {error:#}");
                    }
                }
            });
        sender
    });
    for record in fresh {
        // A full queue drops the record; the agent's next one carries its state.
        let _ = sender.try_send(record);
    }
}

#[cfg(test)]
mod tests;
