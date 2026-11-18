//! Where phase 4 meets the worker's secrets core (`src/secrets/`): the
//! calls it makes there, in one place, until the core serves them
//! (briefs/secrets-remote-core-api.md). Each is the core's to answer; what
//! stands here answers as a worker with no secrets core would.

use anyhow::{Result, anyhow, bail};
use serde_json::Value;
use std::{sync::atomic::AtomicBool, time::Duration};
use vendetta_protocol::secrets::{AuditEntry, SERVICE_PREFIX};

/// How long a provider's method may take, as the worker calls it.
const PROVIDER_TIME: Duration = Duration::from_secs(30);

/// The host serves a machine agent's `secret_*` call by its machine-wrapped
/// key, as for a local agent's (core API A).
pub(crate) fn serve_agent(
    method: &str,
    _params: Value,
    _key: &str,
    _stop: &AtomicBool,
) -> Result<Value> {
    bail!("secrets_unavailable: this worker serves no {method} yet")
}

/// The schemes this worker's own plugins serve.
pub(crate) fn local_schemes() -> Vec<String> {
    crate::plugins::services::list()["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|service| service["name"].as_str()?.strip_prefix(SERVICE_PREFIX))
        .map(str::to_owned)
        .collect()
}

/// The worker's own call to its `secrets-SCHEME` provider (core API D).
pub(crate) fn provider_call(
    scheme: &str,
    method: &str,
    args: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    let service = format!("{SERVICE_PREFIX}{scheme}");
    crate::plugins::services::call_as_worker(
        &service,
        method,
        args,
        None,
        Some(PROVIDER_TIME),
        stop,
    )
    .map_err(|error| {
        let text = format!("{error:#}");
        if vendetta_protocol::secrets::ErrorCode::of(&text).is_some() {
            anyhow!(text)
        } else if text.starts_with("service_unknown") {
            anyhow!("secrets_unavailable: no provider serves {scheme} here")
        } else {
            anyhow!("secrets_failed: the {scheme} provider did not answer")
        }
    })
}

/// Appends an entry to this worker's audit (core API D), naming the person
/// whose call it was (core API E).
pub(crate) fn record_audit(_entry: AuditEntry, _person: Option<&str>) -> Result<()> {
    Ok(())
}
