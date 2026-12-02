//! Each machine's CPU, memory, and disk for the Resources page
//! (docs/dev/plugin-ui-resources.md): `machine_stats`, one provisioner call
//! per runtime (this computer's, each box's), side by side, each bounded.

use super::{link::Link, provisioner::Runtime};
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
use vendetta_protocol::MachineState;

/// A machine's state as the page words it.
fn state(state: Option<MachineState>) -> &'static str {
    match state {
        Some(MachineState::Running) => "running",
        Some(MachineState::Stopped) => "stopped",
        Some(MachineState::Unreachable) => "unreachable",
        Some(MachineState::Unavailable) => "unavailable",
        Some(MachineState::Updating) => "updating",
        None => "absent",
    }
}

/// `{machines: [{name, state, cpu?, memory?, memory_limit?, disk?}]}`: `cpu`
/// a share of its CPU limit, else of this computer's cores; `disk` only when
/// asked, as sizing walks every layer.
pub(crate) fn machine_stats(disk: bool) -> Result<Value> {
    let Some(links) = super::link::links() else {
        return Ok(json!({"machines": []}));
    };
    let settings = links.settings()?;
    let mut groups: Vec<(Runtime, Vec<Arc<Link>>)> = Vec::new();
    for link in links.all() {
        let Ok(runtime) = Runtime::for_machine(&settings, &link.machine) else {
            continue;
        };
        match groups.iter_mut().find(|(r, _)| r.same(&runtime)) {
            Some((_, members)) => members.push(link),
            None => groups.push((runtime, vec![link])),
        }
    }
    let cores = std::thread::available_parallelism().map_or(1, usize::from) as f64;
    let read: Vec<(Vec<Arc<Link>>, HashMap<String, vendetta_provision::Stats>)> =
        std::thread::scope(|scope| {
            let calls: Vec<_> = groups
                .into_iter()
                .map(|(runtime, members)| {
                    scope.spawn(move || {
                        let running: Vec<String> = members
                            .iter()
                            .filter(|l| l.known().state == Some(MachineState::Running))
                            .map(|l| l.machine.container.clone())
                            .collect();
                        let sized: Vec<String> = if disk {
                            members
                                .iter()
                                .map(|l| l.machine.container.clone())
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let found = runtime.stats(&running, &sized).unwrap_or_else(|error| {
                            eprintln!("Machines: their figures: {error:#}");
                            HashMap::new()
                        });
                        (members, found)
                    })
                })
                .collect();
            calls.into_iter().filter_map(|c| c.join().ok()).collect()
        });
    let mut machines: Vec<Value> = read
        .into_iter()
        .flat_map(|(members, found)| {
            members.into_iter().map(move |link| {
                let known = link.known();
                let mut entry = json!({"name": link.machine.name, "state": state(known.state)});
                if let Some(stats) = found.get(&link.machine.container) {
                    if let Some(cpu) = stats.cpu {
                        let of = link.machine.cpus.filter(|c| *c > 0.0).unwrap_or(cores);
                        entry["cpu"] = json!((cpu / of).clamp(0.0, 1.0));
                    }
                    for (field, value) in [
                        ("memory", stats.memory),
                        ("memory_limit", stats.memory_limit),
                        ("disk", stats.disk),
                    ] {
                        if let Some(value) = value {
                            entry[field] = json!(value);
                        }
                    }
                }
                entry
            })
        })
        .collect();
    machines.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(json!({"machines": machines}))
}
