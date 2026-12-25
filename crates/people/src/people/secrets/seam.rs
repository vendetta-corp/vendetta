//! Where sandboxes and people meet the worker's secrets core
//! (`crates/people/src/secrets/`): the calls they make there, in one place.

use anyhow::{Result, anyhow};
use serde_json::Value;
use std::{sync::atomic::AtomicBool, time::Duration};
use vendetta_protocol::secrets::{AgentRef, AuditEntry, ErrorCode, SERVICE_PREFIX};

/// The host serves a sandbox agent's `secret_*` call as it does a local
/// agent's, for `agent` under its sandbox-wrapped key, whose link may be down
/// by the time there is an answer.
pub(crate) fn serve_agent(
    method: &str,
    params: Value,
    agent: AgentRef,
    stop: &AtomicBool,
) -> vendetta_secrets::Handing<'static> {
    vendetta_secrets::methods::serve_handing(
        crate::secrets::worker(),
        method,
        params,
        &vendetta_secrets::Who::Agent(agent),
        stop,
    )
}

/// The schemes this worker's own plugins serve.
pub(crate) fn local_schemes() -> Vec<String> {
    vendetta_plugins::services::list()["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|service| service["name"].as_str()?.strip_prefix(SERVICE_PREFIX))
        .map(str::to_owned)
        .collect()
}

/// The worker's own call to its `secrets-SCHEME` provider, only one the
/// owner trusts: an impostor serving the scheme is never asked.
pub(crate) fn provider_call(
    scheme: &str,
    method: &str,
    args: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    let trusted = crate::secrets::worker()
        .trusted_providers()
        .into_iter()
        .any(|(served, plugin)| served == scheme && plugin != vendetta_secrets::ADMIN_PLUGIN);
    if !trusted {
        return Err(anyhow!(
            "{}: no trusted provider serves {scheme} here",
            ErrorCode::Unavailable.as_str()
        ));
    }
    crate::secrets::providers::provider_call(scheme, method, args, Duration::ZERO, stop)
}

/// Appends an entry to this worker's audit.
pub(crate) fn record_audit(entry: AuditEntry) -> Result<()> {
    crate::secrets::worker().record(entry).map(|_| ())
}
