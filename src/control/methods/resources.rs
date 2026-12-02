//! What the Resources plugin reads of the worker (docs/protocol.md,
//! "Resources"): its machines' figures, this worker's snapshot for the
//! fleet, and every other linked worker's.

use super::*;

pub(super) const METHODS: &[Method] = &[
    ("machine_stats", machine_stats),
    ("resources_snapshot", resources_snapshot),
    ("fleet_resources", fleet_resources),
];

fn machine_stats(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    crate::people::machines::stats::machine_stats(arguments["disk"] == true)
}

/// This worker's host, from its resources plugin; `{off: true}` without one,
/// so the fleet tells a worker without the plugin from one gone.
fn resources_snapshot(control: &mut Control, name: &str, _: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let serving = vendetta_plugins::services::list()["services"]
        .as_array()
        .is_some_and(|services| services.iter().any(|s| s["name"] == "resources"));
    if !serving {
        return Ok(json!({"off": true}));
    }
    vendetta_plugins::services::call_as_worker(
        "resources",
        "snapshot",
        json!({}),
        None,
        Some(std::time::Duration::from_secs(5)),
        &std::sync::atomic::AtomicBool::new(false),
    )
}

/// `{workers: [{id, name, result}]}`: every other linked worker's
/// `resources_snapshot`, and `{id, name, unreachable: true}` for each other
/// enrolled worker that did not answer; none without a coordinator.
fn fleet_resources(control: &mut Control, name: &str, _: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let asked = match crate::worker::fleet::link() {
        Some(link) => crate::worker::fleet::asked(&link, "resources_snapshot", &json!({})),
        None => crate::worker::fleet::Asked {
            answered: Vec::new(),
            unanswered: crate::worker::fleet::unlinked(),
        },
    };
    let mut workers: Vec<Value> = asked
        .answered
        .into_iter()
        .map(|(id, name, result)| json!({"id": id, "name": name, "result": result}))
        .collect();
    workers.extend(
        asked
            .unanswered
            .into_iter()
            .map(|worker| json!({"id": worker.id, "name": worker.name, "unreachable": true})),
    );
    Ok(json!({"workers": workers}))
}
