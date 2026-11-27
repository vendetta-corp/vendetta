//! The worker's side of the scheduler (`crates/scheduler`): what it says of
//! agents ([`Worker`]), and how a due run reaches one (`dispatch`).

pub(crate) mod dispatch;

use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_harness::Capabilities;
use vendetta_scheduler::Schedule;

/// The scheduler's view of this Vendetta's agents and harnesses.
pub(crate) struct Worker;

impl vendetta_scheduler::Agents for Worker {
    fn knows_harness(&self, provider: &str) -> bool {
        if !crate::worker::in_worker() || crate::agents::harness::registry::get(provider).is_some()
        {
            return true;
        }
        // An enabled harness plugin is known before its declaration arrives,
        // as `[harnesses]` takes it.
        let plugin = format!("harness-{provider}");
        crate::config::load_current()
            .is_ok_and(|config| crate::plugins::harness_plugin_names(&config).contains(&plugin))
    }

    fn capabilities(&self, provider: &str) -> Capabilities {
        crate::agents::harness::capabilities(provider)
    }

    fn while_starting(
        &self,
        provider: &str,
        attempt: &mut dyn FnMut() -> Result<Capabilities>,
    ) -> Result<Capabilities> {
        crate::agents::harness_link::while_starting(provider, attempt)
    }

    fn default_provider(&self) -> Result<String> {
        Ok(crate::agents::harnesses::default_provider()?.to_string())
    }

    fn session_file_of(&self, provider: &str, session_id: &str) -> Option<String> {
        crate::chooser::history::session_file_of(provider, session_id)
    }

    fn conversation_deleted(&self, provider: &str, session_id: &str) -> Result<bool> {
        crate::chooser::history::conversation_deleted(provider, session_id)
    }

    fn reusable(
        &self,
        schedule: &Schedule,
        session_id: &str,
        hint: Option<&Path>,
    ) -> Result<Option<PathBuf>> {
        dispatch::reusable(schedule, session_id, hint)
    }

    fn dispatch(&self, socket: &Path, schedule: &Schedule) -> Result<Value> {
        dispatch::dispatch(&crate::hosts::host::at(socket), schedule)
    }

    fn resolve_socket(&self, socket: Option<PathBuf>) -> Result<PathBuf> {
        crate::hosts::host::resolve_socket(socket)
    }

    fn config_path(&self) -> Option<PathBuf> {
        crate::agents::master_start::config_path().map(ToOwned::to_owned)
    }

    fn keep_finished(&self) -> Result<usize> {
        let config = crate::config::load_current()?;
        crate::plugins::identify_kept_harnesses(&config);
        Ok(config.schedules.keep_finished)
    }
}
