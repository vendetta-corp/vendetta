//! Status records: what harnesses' hooks, watches, and native bridges write,
//! read on every scan, and the install command of the harnesses in this
//! process.

use crate::agents::discovery::State;
use crate::agents::providers::registry;
use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Mutex, mpsc},
};
use vendetta_harness::status::HookRecord;

pub(crate) fn directory() -> PathBuf {
    vendetta_protocol::state_directory()
}

/// Each live agent's status records, by pid. Observer hook records newer
/// than the history last saw go to the history too, an exited agent's last
/// ones among them.
pub(super) fn load() -> HashMap<u32, Vec<HookRecord>> {
    // Only the worker keeps the history; a command that lists agents reads it.
    let worker = crate::people::capabilities::in_worker();
    let (agents, observed) = load_from(&directory(), worker);
    if worker {
        journal(observed);
    }
    agents
}

/// The status records in `dir` by pid, and the observer hook records among
/// them. With `clear`, an exited agent's records go once read, its observer
/// records among those journaled: it may have exited before any scan.
fn load_from(
    dir: &std::path::Path,
    clear: bool,
) -> (HashMap<u32, Vec<HookRecord>>, Vec<HookRecord>) {
    // A record renamed over during the listing is still read by its path:
    // missing it would drop a live Claude's session for that scan.
    let json = |path: &std::path::Path| path.extension().is_some_and(|s| s == "json");
    let paths = crate::listing::list(dir, json).unwrap_or_default();
    load_paths(paths.into_iter().map(|(path, _)| path), clear)
}

fn load_paths(
    paths: impl Iterator<Item = PathBuf>,
    clear: bool,
) -> (HashMap<u32, Vec<HookRecord>>, Vec<HookRecord>) {
    let mut hooks: HashMap<u32, Vec<HookRecord>> = HashMap::new();
    let mut observed = Vec::new();
    let mut native: HashMap<(u32, String), (HookRecord, bool)> = HashMap::new();
    for path in paths {
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        let Ok(hook) = serde_json::from_slice::<HookRecord>(&raw) else {
            continue;
        };
        // Only absence proves death: permissions and transient read failures
        // must never remove the last known status of a live agent.
        let bridged = crate::claude::bridge::record_fresh(&path, &hook);
        if !vendetta_protocol::process::alive(hook.pid) {
            if clear {
                if bridged.is_none() && !registry::capabilities(&hook.provider).has_mod {
                    observed.push(hook);
                }
                let _ = fs::remove_file(path);
            }
            continue;
        }
        if let Some(fresh) = bridged {
            let key = (hook.pid, hook.process_start.clone());
            if native.get(&key).is_none_or(|(previous, was_fresh)| {
                (fresh, hook.heartbeat_ms) > (*was_fresh, previous.heartbeat_ms)
            }) {
                native.insert(key, (hook, fresh));
            }
            continue;
        }
        // A harness with the Mod reports only through its native bridge.
        if registry::capabilities(&hook.provider).has_mod {
            continue;
        }
        observed.push(hook.clone());
        hooks.entry(hook.pid).or_default().push(hook);
    }
    for ((pid, _), (mut hook, fresh)) in native {
        let records = hooks.entry(pid).or_default();
        if !fresh {
            hook.state = State::Unknown;
            hook.activity = None;
            hook.question_pending = None;
            hook.detail = "Its native integration is unavailable".into();
            hook.stale = true;
        }
        records.push(hook);
    }
    (hooks, observed)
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
    static JOURNALED: Mutex<Option<HashMap<JournalKey, i64>>> = Mutex::new(None);
    static WRITER: Mutex<Option<mpsc::SyncSender<(HookRecord, bool)>>> = Mutex::new(None);
    let fresh = {
        let mut journaled = JOURNALED.lock().unwrap();
        let journaled = journaled.get_or_insert_with(HashMap::new);
        let fresh = unjournaled(journaled, observed);
        journaled
            .retain(|(pid, start, _), _| !crate::chooser::history::process_exited(*pid, start));
        fresh
    };
    if fresh.is_empty() {
        return;
    }
    let mut writer = WRITER.lock().unwrap();
    let sender = writer.get_or_insert_with(|| {
        let (sender, records) = mpsc::sync_channel::<(HookRecord, bool)>(256);
        let _ = std::thread::Builder::new()
            .name("hook-history".into())
            .spawn(move || {
                for (record, first) in records {
                    // The first record of a conversation after a restart is
                    // most often what the history already holds.
                    if first && crate::chooser::history::hook_journaled(&record) {
                        continue;
                    }
                    if let Err(error) = crate::chooser::history::record_hook(&record) {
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

/// Installs harness `id`'s integration, its hooks running this executable.
pub(crate) fn install(id: &str) -> Result<()> {
    let harness = registry::get(id).with_context(|| format!("Unknown harness: {id}"))?;
    harness.plugin.install(&std::env::current_exe()?)
}

#[cfg(test)]
mod tests;
