//! The coordinator's methods as a worker answers them (docs/protocol.md,
//! "Coordinator"): `coordinator_status` is its link's
//! (`src/worker/coordinator.rs`), `off` until it joins one, `list_workers`
//! what the coordinator last said, `worker_set_icon` and the fleet installs'
//! `plugin_install*` passed on to it, and what only a coordinator serves is
//! refused.

use super::*;
use vendetta_protocol::rpc::coordinator::{
    CoordinatorInvite, CoordinatorLibrary, CoordinatorRemove, CoordinatorStatus,
    CoordinatorStatusReply, ListReleases, ListWorkers, NOT_COORDINATOR, PluginInstallConfirm,
    PluginInstallRetry, PluginInstalls, PluginRuns, RolloutStart, RolloutStatus, WorkerSetIcon,
};

pub(super) const METHODS: &[Method] = &[
    ("coordinator_status", coordinator_status),
    ("list_workers", list_workers),
    ("worker_set_icon", worker_set_icon),
    ("plugin_runs", plugin_runs),
    ("plugin_installs", plugin_installs::<PluginInstalls>),
    (
        "plugin_install_confirm",
        plugin_installs::<PluginInstallConfirm>,
    ),
    (
        "plugin_install_retry",
        plugin_installs::<PluginInstallRetry>,
    ),
    ("coordinator_invite", not_coordinator::<CoordinatorInvite>),
    ("coordinator_remove", not_coordinator::<CoordinatorRemove>),
    ("coordinator_library", not_coordinator::<CoordinatorLibrary>),
    ("list_releases", not_coordinator::<ListReleases>),
    ("rollout_start", not_coordinator::<RolloutStart>),
    ("rollout_status", not_coordinator::<RolloutStatus>),
];

fn coordinator_status(_: &mut Control, _: &str, arguments: Value) -> Result<Value> {
    let _: CoordinatorStatus = serde_json::from_value(arguments)?;
    let status: CoordinatorStatusReply = crate::worker::coordinator::status();
    Ok(serde_json::to_value(status)?)
}

fn list_workers(_: &mut Control, _: &str, arguments: Value) -> Result<Value> {
    let _: ListWorkers = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::worker::coordinator::workers())?)
}

fn plugin_runs(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let _: PluginRuns = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(
        crate::worker::coordinator::plugin_runs(),
    )?)
}

fn worker_set_icon(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let set: WorkerSetIcon = serde_json::from_value(arguments)?;
    crate::worker::coordinator::set_icon(&set)?;
    Ok(json!({}))
}

/// The coordinator's fleet installs, for the owner at their terminal alone
/// (no agent, no plugin): asked over the link as given.
fn plugin_installs<T: serde::de::DeserializeOwned + serde::Serialize>(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    control.require_terminal_owner(name)?;
    let request: T = serde_json::from_value(arguments)?;
    crate::worker::coordinator::installs_call(name, serde_json::to_value(request)?)
}

fn not_coordinator<T: serde::de::DeserializeOwned>(
    _: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    let _: T = serde_json::from_value(arguments)?;
    bail!("{NOT_COORDINATOR}: {name} is a coordinator's; this is a worker")
}
