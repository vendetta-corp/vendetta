//! What the Resources plugin reads of the worker (docs/protocol.md,
//! "Resources"): its sandboxes' figures, this worker's snapshot for the
//! fleet, and every other linked worker's.

use super::*;
use vendetta_protocol::rpc::control::{
    FleetHosts, FleetResources, HostResources, ResourcesSnapshot, WorkerMemory, WorkerResources,
};

pub(super) const METHODS: &[Method] = &[
    ("sandbox_stats", sandbox_stats),
    ("resources_snapshot", resources_snapshot),
    ("fleet_resources", fleet_resources),
    ("worker_memory", worker_memory),
];

/// What holds the worker's heap, sampled as it runs: the owner's alone, since
/// its stacks name the worker's code.
fn worker_memory(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_or_worker(name)?;
    let args: WorkerMemory = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(crate::worker::heap::report(
        args.top.unwrap_or(30).min(500),
    ))?)
}

fn sandbox_stats(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let args: vendetta_protocol::rpc::people::SandboxStats = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(
        vendetta_people::people::sandboxes::stats::sandbox_stats(args.disk)?,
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
/// `resources_snapshot`, and `{id, name, unreachable: true}` for each other
/// enrolled worker that did not answer; none without a coordinator.
fn fleet_resources(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let _: FleetResources = serde_json::from_value(arguments)?;
    let asked = match vendetta_base::link::link() {
        Some(link) => crate::worker::fleet::asked(&link, "resources_snapshot", &json!({})),
        None => crate::worker::fleet::Asked {
            answered: Vec::new(),
            unanswered: crate::worker::fleet::unlinked(),
        },
    };
    let mut workers: Vec<WorkerResources> = asked
        .answered
        .into_iter()
        .filter_map(|(id, name, result)| {
            Some(WorkerResources {
                id,
                name,
                result: Some(serde::Deserialize::deserialize(&*result).ok()?),
                unreachable: false,
            })
        })
        .collect();
    workers.extend(asked.unanswered.into_iter().map(|worker| WorkerResources {
        id: worker.id,
        name: worker.name,
        result: None,
        unreachable: true,
    }));
    Ok(serde_json::to_value(FleetHosts { workers })?)
}
