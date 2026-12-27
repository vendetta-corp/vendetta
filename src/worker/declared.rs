//! Declared agents of the project files other workers run: a stop here is
//! paused by the worker that runs the file, or in a sandbox by its host, before
//! anything is signalled, so it lasts.

use super::{fleet::on_worker, one_call::send};
use anyhow::{Context, Result};
use serde_json::json;
use std::time::{Duration, Instant};
use vendetta_agents::agents::bindings::Elsewhere;
use vendetta_people::people::sandboxes::host_calls;
use vendetta_projects::projects::registry;
use vendetta_protocol::rpc::control::{DeclaredPaused, PauseDeclared};
use vendetta_protocol_rt::deadline;

/// How long the file's worker has to answer.
const WAIT: Duration = Duration::from_secs(10);

pub(crate) const ELSEWHERE: Elsewhere = Elsewhere {
    bindings: registry::bindings_elsewhere,
    pause,
};

fn pause(worker: Option<&str>, keys: &[&str; 2], paused: bool) -> Result<bool> {
    let wait = vendetta_protocol::deadline("PAUSE_DECLARED", WAIT);
    let asked = |keys: Vec<String>| serde_json::to_value(PauseDeclared { keys, paused });
    let (runs, answer) = if vendetta_base::settings::sandboxes::inside() {
        let own = keys.map(str::to_owned).to_vec();
        let payload = json!({"pause_declared": asked(own)?});
        ("this sandbox's host", host_calls::ask(payload, wait))
    } else {
        // Nobody known runs the file now, so nobody starts the agent again; on a
        // host another worker made, that one finds the stop itself.
        let Some(worker) = worker else {
            return Ok(false);
        };
        let me = vendetta_base::enrollment::worker_id().unwrap_or_default();
        let wrapped = |key: &str| match vendetta_protocol::worker_identity(key) {
            Some(_) => Some(key.to_owned()),
            None => vendetta_protocol::worker_key(&me, key),
        };
        let keys = keys.iter().filter_map(|key| wrapped(key)).collect();
        let call = on_worker(worker, "pause_declared", asked(keys)?);
        let answer = vendetta_base::link::link()
            .context("this computer is not linked to the coordinator")
            .and_then(|link| deadline::by(Instant::now() + wait, || send(&link, call)));
        (worker, answer)
    };
    let answer = answer.map_err(|error| {
        anyhow::anyhow!(
            "declared: {runs} runs the vendetta.toml that keeps this agent running and did not \
             answer, so it would start it again; nothing was stopped, try again once it is \
             back: {error:#}"
        )
    })?;
    Ok(serde_json::from_value::<DeclaredPaused>(answer)?.changed)
}
