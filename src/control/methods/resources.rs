//! What the Resources plugin reads of the worker (docs/protocol.md,
//! "Resources"): its machines' figures, this worker's snapshot for the
//! fleet, and every other linked worker's.

use super::*;
use vendetta_protocol::rpc::control::{
    FleetHosts, FleetResources, HostResources, ResourcesSnapshot, WorkerResources,
};

pub(super) const METHODS: &[Method] = &[
    ("machine_stats", machine_stats),
    ("resources_snapshot", resources_snapshot),
    ("fleet_resources", fleet_resources),
];

fn machine_stats(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let args: vendetta_protocol::rpc::people::MachineStats = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(
        crate::people::machines::stats::machine_stats(args.disk)?,
    )?)
}

/// This worker's host, from its resources plugin; `{off: true}` without one,
/// so the fleet tells a worker without the plugin from one gone.
fn resources_snapshot(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let _: ResourcesSnapshot = serde_json::from_value(arguments)?;
    let serving = vendetta_plugins::services::list()["services"]
        .as_array()
        .is_some_and(|services| services.iter().any(|s| s["name"] == "resources"));
    if !serving {
        return Ok(serde_json::to_value(HostResources {
            off: true,
            ..HostResources::default()
        })?);
    }
    let snapshot: HostResources =
        serde_json::from_value(vendetta_plugins::services::call_as_worker(
            "resources",
            "snapshot",
            json!({}),
            None,
            Some(std::time::Duration::from_secs(5)),
            &std::sync::atomic::AtomicBool::new(false),
        )?)?;
    Ok(serde_json::to_value(snapshot)?)
}

/// `{workers: [{id, name, result}]}`: every other linked worker's
/// `resources_snapshot`; none without a coordinator.
fn fleet_resources(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let _: FleetResources = serde_json::from_value(arguments)?;
    let Some(link) = crate::worker::fleet::link() else {
        return Ok(serde_json::to_value(FleetHosts::default())?);
    };
    let workers = crate::worker::fleet::fleet(&link, "resources_snapshot", &json!({}))
        .into_iter()
        .filter_map(|(id, name, result)| {
            Some(WorkerResources {
                id,
                name,
                result: serde_json::from_value(result).ok()?,
            })
        })
        .collect();
    Ok(serde_json::to_value(FleetHosts { workers })?)
}
