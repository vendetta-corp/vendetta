//! The plugin processes the worker spawned, which alone it trusts as plugins:
//! by pid and Linux process start time, with each one's name and manifest,
//! and the health each reported.

use crate::Manifest;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const HEALTH_STATES: [&str; 3] = ["starting", "running", "unavailable"];

/// A supervised plugin's name and manifest.
pub type Supervised = (String, Manifest);

/// Plugin processes the worker spawned, by pid and Linux process start time,
/// with each one's name and manifest, and the health each reported. A pid
/// alone is never trusted.
#[derive(Clone, Default)]
pub struct Supervision {
    trusted: Arc<Mutex<HashMap<(u32, String), Supervised>>>,
    health: Arc<Mutex<HashMap<String, String>>>,
    harness: Option<Arc<HarnessHooks>>,
    leases: Option<Arc<LeaseGate>>,
    lease_lifecycle: Option<Arc<LeaseLifecycle>>,
    lease_unwanted: Option<Arc<LeaseUnwanted>>,
    elsewhere: Option<(&'static [&'static str], Arc<Elsewhere>)>,
    /// Told each time a plugin's reported health changes.
    changed: Option<Arc<dyn Fn() + Send + Sync>>,
    /// When set, the live supervised processes are written here for other
    /// processes on the same computer to check.
    state_file: Option<PathBuf>,
}

#[derive(Clone, Serialize, Deserialize)]
struct SupervisedEntry {
    pid: u32,
    start: String,
    name: String,
    approves_secrets: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

struct CachedSupervisedFile {
    path: PathBuf,
    stamp: Option<FileStamp>,
    entries: Vec<SupervisedEntry>,
}

static SUPERVISED_FILE_CACHE: Mutex<Option<CachedSupervisedFile>> = Mutex::new(None);

/// The name and `approves_secrets` flag of live process `pid` if it is listed
/// in `path` (written by [`Supervision::with_state_file`]) with its current
/// process start time.
pub fn supervised_in_file(path: &Path, pid: u32) -> Option<(String, bool)> {
    let start = vendetta_protocol_rt::process::process_start(pid);
    if start.is_empty() {
        return None;
    }
    let stamp = file_stamp(path);
    let mut cache = SUPERVISED_FILE_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entries = if let Some(cached) = cache.as_ref()
        && cached.path == path
        && cached.stamp == stamp
    {
        &cached.entries
    } else {
        let entries = stamp
            .as_ref()
            .and_then(|_| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<SupervisedEntry>>(&bytes).ok())
            .unwrap_or_default();
        *cache = Some(CachedSupervisedFile {
            path: path.to_path_buf(),
            stamp,
            entries,
        });
        &cache.as_ref().unwrap().entries
    };
    entries
        .iter()
        .find(|entry| entry.pid == pid && entry.start == start)
        .map(|entry| (entry.name.clone(), entry.approves_secrets))
}

/// Whether this worker holds a job's lease now, asked by the plugin that
/// runs the job each time its supervisor looks (docs/plugins.md, "Leases").
pub type LeaseGate = dyn Fn(&str) -> bool + Send + Sync;

/// Hook told when a leased plugin process starts (`true`) or exits (`false`).
pub type LeaseLifecycle = dyn Fn(&str, bool) + Send + Sync;

/// Hook told when a leased plugin stops wanting its lease after repeated crashes.
pub type LeaseUnwanted = dyn Fn(&str) + Send + Sync;

/// Whether another process runs a plugin for this worker now, such as its
/// coordinator's proxies (docs/dev/coordinator-proxies.md): it waits in
/// standby until it runs here again.
pub type Elsewhere = dyn Fn(&str) -> bool + Send + Sync;

/// What the worker does as a harness plugin's process starts and ends.
pub struct HarnessHooks {
    pub spawned: Box<dyn Fn(&str) + Send + Sync>,
    pub exited: Box<dyn Fn(&str) + Send + Sync>,
}

impl Supervision {
    /// The worker's: `harness` hears each harness plugin's start and end.
    pub fn new(harness: HarnessHooks) -> Self {
        Self {
            harness: Some(Arc::new(harness)),
            ..Self::default()
        }
    }

    /// The worker's, with a coordinator's leases: a plugin with a `lease`
    /// runs only while `gate` says this worker holds its job.
    pub fn with_leases(mut self, gate: Arc<LeaseGate>) -> Self {
        self.leases = Some(gate);
        self
    }

    /// Told when a leased plugin process actually starts (`true`) and after it
    /// has exited (`false`), so a lease handover releases only once stopped.
    pub fn with_lease_lifecycle(mut self, hook: Arc<LeaseLifecycle>) -> Self {
        self.lease_lifecycle = Some(hook);
        self
    }

    /// Told when a leased plugin backs off after repeated failures so this
    /// worker releases and stops asking for `job`'s lease immediately.
    pub fn with_lease_unwanted(mut self, hook: Arc<LeaseUnwanted>) -> Self {
        self.lease_unwanted = Some(hook);
        self
    }

    /// Whether `job` may run here: always, without a gate.
    pub fn leased(&self, job: &str) -> bool {
        self.leases.as_ref().is_none_or(|gate| gate(job))
    }

    /// Records that a plugin process running under `job`'s lease started or exited.
    pub fn lease_running(&self, job: &str, running: bool) {
        if let Some(hook) = &self.lease_lifecycle {
            hook(job, running);
        }
    }

    /// Tells the lease manager that this worker no longer wants `job` (e.g.
    /// after repeated crash failures), releasing it at once.
    pub fn lease_unwanted(&self, job: &str) {
        if let Some(hook) = &self.lease_unwanted {
            hook(job);
        }
    }

    /// The worker's, with plugins `names` run elsewhere while `gate` says so.
    pub fn with_elsewhere(mut self, names: &'static [&'static str], gate: Arc<Elsewhere>) -> Self {
        self.elsewhere = Some((names, gate));
        self
    }

    /// The worker's, with `changed` told each time a plugin's health changes,
    /// so its loop writes the plugins' states then, not a tick later.
    pub fn with_health_changed(mut self, changed: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.changed = Some(changed);
        self
    }

    /// Writes the live supervised processes to `path` on each change.
    pub fn with_state_file(mut self, path: PathBuf) -> Self {
        self.state_file = Some(path);
        let trusted = self.trusted.lock().unwrap();
        self.persist_locked(&trusted);
        drop(trusted);
        self
    }

    fn persist_locked(&self, trusted: &HashMap<(u32, String), Supervised>) {
        let Some(path) = &self.state_file else {
            return;
        };
        let entries: Vec<SupervisedEntry> = trusted
            .iter()
            .map(|((pid, start), (name, manifest))| SupervisedEntry {
                pid: *pid,
                start: start.clone(),
                name: name.clone(),
                approves_secrets: manifest.approves_secrets,
            })
            .collect();
        if let Ok(bytes) = serde_json::to_vec(&entries) {
            let _ = vendetta_protocol_rt::write_private(path, &bytes);
        }
    }

    /// Whether plugin `name` may run elsewhere: its supervisor then looks often.
    pub fn may_run_elsewhere(&self, name: &str) -> bool {
        self.elsewhere
            .as_ref()
            .is_some_and(|(names, _)| names.contains(&name))
    }

    /// Whether plugin `name` runs here now, not elsewhere.
    pub fn runs_here(&self, name: &str) -> bool {
        self.elsewhere
            .as_ref()
            .is_none_or(|(names, gate)| !names.contains(&name) || !gate(name))
    }

    pub fn trust(&self, plugin: &str, manifest: Manifest, pid: u32, start: String) {
        {
            let mut trusted = self.trusted.lock().unwrap();
            trusted.insert((pid, start), (plugin.to_owned(), manifest));
            self.persist_locked(&trusted);
        }
        if manifest.harness
            && let Some(hooks) = &self.harness
        {
            (hooks.spawned)(plugin);
        }
    }

    pub fn revoke(&self, pid: u32, start: &str) {
        let revoked = {
            let mut trusted = self.trusted.lock().unwrap();
            let revoked = trusted.remove(&(pid, start.to_owned()));
            self.persist_locked(&trusted);
            revoked
        };
        if let Some((plugin, manifest)) = revoked
            && manifest.harness
            && let Some(hooks) = &self.harness
        {
            (hooks.exited)(&plugin);
        }
    }

    /// [`Self::harness_plugin`] of process `pid` started at `start`.
    pub fn harness_plugin_as(&self, pid: u32, start: &str) -> Option<(String, String)> {
        let (name, manifest) = self.supervised_as(pid, start)?;
        manifest.harness.then(|| (name, start.to_owned()))
    }

    /// [`Self::supervised`] of process `pid` started at `start`, as read
    /// when it connected.
    pub fn supervised_as(&self, pid: u32, start: &str) -> Option<Supervised> {
        if start.is_empty() {
            return None;
        }
        self.trusted
            .lock()
            .unwrap()
            .get(&(pid, start.to_owned()))
            .cloned()
    }

    /// A live supervised peer that serves a harness: its name and start time.
    pub fn harness_plugin(&self, pid: u32) -> Option<(String, String)> {
        let start = vendetta_protocol_rt::process::process_start(pid);
        let (name, manifest) = self.supervised(pid)?;
        manifest.harness.then_some((name, start))
    }

    /// The plugin name for a live peer, or none for any other process. The
    /// start time is read now, so a recycled pid is never trusted.
    pub fn plugin(&self, pid: u32) -> Option<String> {
        self.supervised(pid).map(|(name, _)| name)
    }

    /// The name and manifest of a live supervised peer.
    pub fn supervised(&self, pid: u32) -> Option<Supervised> {
        let start = vendetta_protocol_rt::process::process_start(pid);
        if start.is_empty() {
            return None;
        }
        self.trusted.lock().unwrap().get(&(pid, start)).cloned()
    }

    /// Refuses `method` unless the peer is a supervised plugin whose manifest
    /// grants it the role `has` reads (docs/plugins.md, "Roles").
    pub fn role(
        &self,
        pid: u32,
        method: &str,
        role: &str,
        has: fn(&Manifest) -> bool,
    ) -> Result<()> {
        ensure!(
            self.supervised(pid)
                .is_some_and(|(_, manifest)| has(&manifest)),
            "{method} is only available to the supervised plugin that {role}"
        );
        Ok(())
    }

    pub fn report(&self, plugin: &str, state: &str) -> Result<()> {
        ensure!(
            HEALTH_STATES.contains(&state),
            "Health must be starting, running, or unavailable"
        );
        let before = self
            .health
            .lock()
            .unwrap()
            .insert(plugin.to_owned(), state.to_owned());
        if before.as_deref() != Some(state)
            && let Some(changed) = &self.changed
        {
            changed();
        }
        Ok(())
    }

    pub fn health(&self, plugin: &str) -> Option<String> {
        self.health.lock().unwrap().get(plugin).cloned()
    }

    pub fn forget_health(&self, plugin: &str) {
        self.health.lock().unwrap().remove(plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_trust_writes_every_plugin_to_the_state_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("supervised.json");
        let supervision = Supervision::default().with_state_file(path.clone());
        let barrier = Arc::new(std::sync::Barrier::new(20));

        let threads: Vec<_> = (0..20u32)
            .map(|i| {
                let supervision = supervision.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    supervision.trust(
                        &format!("plugin-{i}"),
                        Manifest::default(),
                        10_000 + i,
                        format!("start-{i}"),
                    );
                })
            })
            .collect();
        for handle in threads {
            handle.join().unwrap();
        }

        let bytes = std::fs::read(&path).unwrap();
        let entries: Vec<SupervisedEntry> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(entries.len(), 20);
        for i in 0..20u32 {
            assert!(
                entries
                    .iter()
                    .any(|e| e.pid == 10_000 + i && e.name == format!("plugin-{i}")),
                "missing plugin-{i}"
            );
        }
    }
}
