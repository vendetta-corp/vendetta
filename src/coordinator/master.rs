//! Which worker runs the Master (docs/coordinator.md, "The Master"):
//! `[coordinator] master_worker` when it names an enrolled worker, else the
//! first worker enrolled. The one place this is decided: the link tells
//! each worker at hello and again when it changes, leases go to the same
//! worker first, and calls for the Master go there. The coordinator rereads
//! its config, so a change of `master_worker` moves the Master with no restart.

use super::{MasterWorker, registry::Registry};
use std::{path::PathBuf, sync::Mutex, time::Duration};

pub struct Master {
    config: PathBuf,
    configured: Mutex<Option<String>>,
}

impl Master {
    pub fn new(config: PathBuf, configured: Option<String>) -> Self {
        Self {
            config,
            configured: Mutex::new(configured),
        }
    }

    /// Rereads `master_worker`; a config that does not read changes nothing.
    pub fn refresh(&self) {
        if let Ok(config) = super::Config::load(&self.config) {
            *self.configured.lock().unwrap() = config.coordinator.master_worker;
        }
    }

    /// `master_worker` as configured, by name.
    pub fn configured(&self) -> Option<String> {
        self.configured.lock().unwrap().clone()
    }

    /// The worker that runs the Master now: the configured one while it is
    /// enrolled, else none; with none configured, the first enrolled.
    pub fn resolve(&self, registry: &Registry) -> Option<MasterWorker> {
        let records = registry.records();
        let chosen = match self.configured() {
            Some(name) => records.iter().find(|record| record.name == name),
            None => records.iter().min_by_key(|record| record.enrolled_ms),
        }?;
        Some(MasterWorker {
            id: chosen.id.clone(),
            name: chosen.name.clone(),
        })
    }
}

/// How often the coordinator rereads `master_worker`.
pub fn every() -> Duration {
    vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2))
}
