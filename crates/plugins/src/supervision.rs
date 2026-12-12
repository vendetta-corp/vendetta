//! The plugin processes the worker spawned, which alone it trusts as plugins:
//! by pid and Linux process start time, with each one's name and manifest,
//! and the health each reported.

use crate::Manifest;
use anyhow::{Result, ensure};
use std::{
    collections::HashMap,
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
    elsewhere: Option<(&'static [&'static str], Arc<Elsewhere>)>,
    /// Told each time a plugin's reported health changes.
    changed: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Whether this worker holds a job's lease now, asked by the plugin that
/// runs the job each time its supervisor looks (docs/plugins.md, "Leases").
pub type LeaseGate = dyn Fn(&str) -> bool + Send + Sync;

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

    /// Whether `job` may run here: always, without a gate.
    pub fn leased(&self, job: &str) -> bool {
        self.leases.as_ref().is_none_or(|gate| gate(job))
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
        self.trusted
            .lock()
            .unwrap()
            .insert((pid, start), (plugin.to_owned(), manifest));
        if manifest.harness
            && let Some(hooks) = &self.harness
        {
            (hooks.spawned)(plugin);
        }
    }

    pub fn revoke(&self, pid: u32, start: &str) {
        let revoked = self
            .trusted
            .lock()
            .unwrap()
            .remove(&(pid, start.to_owned()));
        if let Some((plugin, manifest)) = revoked
            && manifest.harness
            && let Some(hooks) = &self.harness
        {
            (hooks.exited)(&plugin);
        }
    }

    /// A live supervised peer that serves a harness: its name and start time.
    pub fn harness_plugin(&self, pid: u32) -> Option<(String, String)> {
        let start = vendetta_protocol::process::process_start(pid);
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
        let start = vendetta_protocol::process::process_start(pid);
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

    /// The live plugins that show secrets' approval cards in chats
    /// (Telegram, Discord): `approves_secrets`, the app plugin aside.
    pub fn chat_approvers(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .trusted
            .lock()
            .unwrap()
            .values()
            .filter(|(_, manifest)| manifest.approves_secrets && !manifest.serves_apps)
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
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
