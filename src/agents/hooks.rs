//! Status records: those observer hooks write, read on every scan, and the
//! hook and install commands of the harnesses in this process.

use crate::agents::discovery::State;
use crate::agents::providers::registry;
use anyhow::{Context, Result};
use std::{collections::HashMap, fs, io::Read, path::PathBuf};
use vendetta_harness::status::HookRecord;

pub(crate) fn directory() -> PathBuf {
    vendetta_protocol::state_directory()
}

pub(super) fn load() -> HashMap<u32, Vec<HookRecord>> {
    load_from(&directory())
}

fn load_from(dir: &std::path::Path) -> HashMap<u32, Vec<HookRecord>> {
    // A record renamed over during the listing is still read by its path:
    // missing it would drop a live Claude's session for that scan.
    let json = |path: &std::path::Path| path.extension().is_some_and(|s| s == "json");
    let paths = crate::listing::list(dir, json).unwrap_or_default();
    load_paths(paths.into_iter().map(|(path, _)| path))
}

fn load_paths(paths: impl Iterator<Item = PathBuf>) -> HashMap<u32, Vec<HookRecord>> {
    let mut hooks: HashMap<u32, Vec<HookRecord>> = HashMap::new();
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
        if !vendetta_protocol::process::alive(hook.pid) {
            let _ = fs::remove_file(path);
            continue;
        }
        if let Some(fresh) = crate::claude::bridge::record_fresh(&path, &hook) {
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
    hooks
}

/// Records hook input on stdin for harness `id`'s agent.
pub(crate) fn record(id: &str) -> Result<()> {
    let harness = registry::get(id).with_context(|| format!("Unknown harness: {id}"))?;
    let mut raw = Vec::new();
    std::io::stdin()
        .take(vendetta_provider::hooks::MAX_HOOK_INPUT as u64 + 1)
        .read_to_end(&mut raw)?;
    let Some(record) = vendetta_provider::hooks::observe(harness.plugin, &raw)? else {
        return Ok(());
    };
    record.write(&directory())?;
    crate::chooser::history::record_hook(&record)?;
    Ok(())
}

/// Installs harness `id`'s integration, its hooks running this executable.
pub(crate) fn install(id: &str) -> Result<()> {
    let harness = registry::get(id).with_context(|| format!("Unknown harness: {id}"))?;
    harness.plugin.install(&std::env::current_exe()?)
}

#[cfg(test)]
mod tests;
