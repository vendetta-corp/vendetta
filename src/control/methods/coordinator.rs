//! The coordinator's methods as a worker answers them (docs/protocol.md,
//! "Coordinator"): `coordinator_status` is its link's
//! (`src/worker/coordinator.rs`), `off` until it joins one, and what only a
//! coordinator serves is refused.

use super::*;
use vendetta_protocol::rpc::coordinator::{
    CoordinatorInvite, CoordinatorRemove, CoordinatorStatus, CoordinatorStatusReply, ListReleases,
    ListWorkers, NOT_COORDINATOR, RolloutStart, RolloutStatus,
};

pub(super) const METHODS: &[Method] = &[
    ("coordinator_status", coordinator_status),
    ("list_workers", not_coordinator::<ListWorkers>),
    ("coordinator_invite", not_coordinator::<CoordinatorInvite>),
    ("coordinator_remove", not_coordinator::<CoordinatorRemove>),
    ("list_releases", not_coordinator::<ListReleases>),
    ("rollout_start", not_coordinator::<RolloutStart>),
    ("rollout_status", not_coordinator::<RolloutStatus>),
];

fn coordinator_status(_: &mut Control, _: &str, arguments: Value) -> Result<Value> {
    let _: CoordinatorStatus = serde_json::from_value(arguments)?;
    let status: CoordinatorStatusReply = crate::worker::coordinator::status();
    Ok(serde_json::to_value(status)?)
}

fn not_coordinator<T: serde::de::DeserializeOwned>(
    _: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    let _: T = serde_json::from_value(arguments)?;
    bail!("{NOT_COORDINATOR}: {name} is a coordinator's; this is a worker")
}
