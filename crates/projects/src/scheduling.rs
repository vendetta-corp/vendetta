//! The worker's side of the scheduler (`crates/scheduler`): what it says of
//! agents ([`Worker`]), and how a due run reaches one (`dispatch`).

pub mod dispatch;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_harness::Capabilities;
use vendetta_protocol::rpc::coordinator::{COORDINATOR_UNREACHABLE, LEASE_STALE};
use vendetta_scheduler::{Change, Claimed, Committed, Record, Schedule};

/// How long the worker may take to run a schedule on another.
const ASK_TIME: Duration = Duration::from_secs(190);

/// The scheduler's view of this Vendetta's agents and harnesses.
pub struct Worker;

impl vendetta_scheduler::Agents for Worker {
    fn check_place(&self, place: &str, provider: &str) -> anyhow::Result<()> {
        if let Some(why) = crate::rules::harness_denied(place, provider)? {
            let place = crate::rules::place(place).map_or_else(|| place.to_owned(), |p| p.name);
            anyhow::bail!(
                "{}: {provider} may not run on {place}: {why}",
                vendetta_protocol::rpc::projects::refusals::HARNESS_DENIED
            );
        }
        Ok(())
    }

    fn knows_harness(&self, provider: &str) -> bool {
        if !vendetta_base::in_worker() || vendetta_base::harnesses::get(provider).is_some() {
            return true;
        }
        // An enabled harness plugin is known before its declaration arrives,
        // as `[harnesses]` takes it.
        let plugin = format!("harness-{provider}");
        vendetta_base::config::load_current().is_ok_and(|config| {
            vendetta_plugins::harness_plugin_names(&config.plugins).contains(&plugin)
        })
    }

    fn capabilities(&self, provider: &str) -> Capabilities {
        vendetta_agents::agents::harness::capabilities(provider)
    }

    fn while_starting(
        &self,
        provider: &str,
        attempt: &mut dyn FnMut() -> Result<Capabilities>,
    ) -> Result<Capabilities> {
        vendetta_agents::agents::harness_link::while_starting(provider, attempt)
    }

    fn default_provider(&self) -> Result<String> {
        Ok(vendetta_agents::agents::harnesses::default_provider()?.to_string())
    }

    fn session_file_of(&self, provider: &str, session_id: &str) -> Option<String> {
        vendetta_agents::agents::history::session_file_of(provider, session_id)
    }

    fn conversation_deleted(&self, provider: &str, session_id: &str) -> Result<bool> {
        vendetta_agents::agents::history::conversation_deleted(provider, session_id)
    }

    fn reusable(
        &self,
        schedule: &Schedule,
        session_id: &str,
        hint: Option<&Path>,
    ) -> Result<Option<PathBuf>> {
        dispatch::reusable(schedule, session_id, hint)
    }

    fn dispatch(&self, socket: &Path, schedule: &Schedule, beat: &dyn Fn()) -> Result<Value> {
        dispatch::await_worker()?;
        beat();
        if self.coordinated().is_some() {
            dispatch::await_homes(schedule)?;
            beat();
        }
        dispatch::dispatch(&vendetta_agents::terminals::terminal::at(socket), schedule)
    }

    fn resolve_socket(&self, socket: Option<PathBuf>) -> Result<PathBuf> {
        vendetta_agents::terminals::terminal::resolve_socket(socket)
    }

    fn config_path(&self) -> Option<PathBuf> {
        vendetta_base::config::running().map(ToOwned::to_owned)
    }

    fn keep_finished(&self) -> Result<usize> {
        let config = vendetta_base::config::load_current()?;
        vendetta_agents::agents::harness_plugins::identify_kept_harnesses(&config);
        Ok(config.schedules.keep_finished)
    }

    fn coordinated(&self) -> Option<String> {
        vendetta_base::enrollment::enrolled_id()
    }

    fn ask_worker(&self, method: &str, params: Value) -> Result<Option<Value>> {
        if self.coordinated().is_none() {
            return Ok(None);
        }
        let socket = vendetta_protocol_rt::socket_path()?;
        let Ok(client) = vendetta_protocol_rt::Client::connect(&socket, "schedule") else {
            return Ok(None);
        };
        client.call_timeout(method, params, ASK_TIME).map(Some)
    }

    /// The agent running this command, as the worker finds it among the
    /// command's ancestors; none outside every agent or with no worker.
    fn caller(&self) -> Result<Option<vendetta_scheduler::Caller>> {
        let Ok(socket) = vendetta_protocol_rt::socket_path() else {
            return Ok(None);
        };
        let Ok(client) = vendetta_protocol_rt::Client::connect(&socket, "cli") else {
            return Ok(None);
        };
        let Ok(reply) = client.request(&vendetta_protocol::rpc::alerts::AgentKey {}) else {
            return Ok(None);
        };
        let key = reply.conversation_key;
        let listing = client.call("list_agents", json!({}))?;
        let agent = listing["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|agent| agent["conversation_key"] == key.as_str())
            .with_context(|| format!("Your conversation {key} is not listed"))?;
        let text = |name: &str| agent[name].as_str().unwrap_or_default().to_owned();
        let (provider, session_id) = (text("provider"), text("session_id"));
        anyhow::ensure!(
            !session_id.is_empty(),
            "Your provider has not named this conversation yet: pass --session-id, --new, or --reuse"
        );
        Ok(Some(vendetta_scheduler::Caller {
            session_file: self.session_file_of(&provider, &session_id),
            cwd: PathBuf::from(text("cwd")),
            project: text("project"),
            provider,
            session_id,
        }))
    }

    /// Through the link: the worker's own, or the worker's `schedule_sync`
    /// for a scheduler or CLI beside it. A plugin's schedule names the job
    /// of its plugin's lease, which the coordinator runs it under.
    fn commit(&self, changes: &[Change]) -> Result<Committed> {
        let config = vendetta_base::config::load_current().ok();
        let changes = changes
            .iter()
            .map(|change| {
                let mut value = serde_json::to_value(change)?;
                if let Some(job) = change
                    .after
                    .as_ref()
                    .and_then(|record| record.schedule.plugin.as_deref())
                    .and_then(|plugin| {
                        config
                            .as_ref()?
                            .plugins
                            .get(plugin)
                            .and_then(|settings| settings.lease_job(plugin))
                    })
                {
                    value["job"] = json!(job);
                }
                Ok(value)
            })
            .collect::<Result<Vec<Value>>>()?;
        let answer = coordinated("schedules_commit", json!({ "changes": changes }))?;
        Ok(serde_json::from_value(answer)?)
    }

    fn claim(&self, record: &Record) -> Claimed {
        match coordinated("schedules_claim", json!({ "record": record })) {
            Ok(answer) => Claimed::Recorded {
                version: answer["version"].as_u64().unwrap_or(0),
            },
            Err(error) => {
                let error = format!("{error:#}");
                if error.contains(LEASE_STALE) {
                    Claimed::Stale(error)
                } else {
                    Claimed::Offline
                }
            }
        }
    }
}

/// A call on the coordinator's schedules: on the link in the worker, else
/// through the worker's `schedule_sync`.
fn coordinated(method: &str, params: Value) -> Result<Value> {
    if vendetta_base::in_worker() {
        return vendetta_base::link::schedules(method, params);
    }
    let client =
        vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "schedule")
            .map_err(|error| {
                anyhow::anyhow!("{COORDINATOR_UNREACHABLE}: the worker is not running: {error:#}")
            })?;
    client.call("schedule_sync", json!({"method": method, "params": params}))
}
