//! Each sandbox's CPU, memory, and disk for the Resources page
//! (docs/dev/plugin-ui-resources.md): `sandbox_stats`, one provisioner call
//! per runtime (this host's, each host's), side by side, each bounded.

use super::{link::Link, provisioner::Runtime};
use anyhow::Result;
use std::{collections::HashMap, sync::Arc};
use vendetta_protocol::SandboxState;
use vendetta_protocol::rpc::people as wire;

/// Each runtime's sandboxes and what it read of them.
type Read = Vec<(Vec<Arc<Link>>, HashMap<String, vendetta_provision::Stats>)>;

/// `{sandboxes: [{name, state, cpu?, memory?, memory_limit?, disk?}]}`: `cpu`
/// a share of its CPU limit, else of this host's cores; `disk` only when
/// asked, as sizing walks every layer.
pub(crate) fn sandbox_stats(disk: bool) -> Result<wire::SandboxStatsList> {
    let Some(links) = super::link::links() else {
        return Ok(wire::SandboxStatsList::default());
    };
    let settings = links.settings()?;
    let mut groups: Vec<(Runtime, Vec<Arc<Link>>)> = Vec::new();
    for link in links.all() {
        let Ok(runtime) = Runtime::for_sandbox(&settings, &link.sandbox) else {
            continue;
        };
        match groups.iter_mut().find(|(r, _)| r.same(&runtime)) {
            Some((_, members)) => members.push(link),
            None => groups.push((runtime, vec![link])),
        }
    }
    let cores = std::thread::available_parallelism().map_or(1, usize::from) as f64;
    let read: Read = std::thread::scope(|scope| {
        let calls: Vec<_> = groups
            .into_iter()
            .map(|(runtime, members)| {
                scope.spawn(move || {
                    let running: Vec<String> = members
                        .iter()
                        .filter(|l| l.known().state == Some(SandboxState::Running))
                        .map(|l| l.sandbox.container.clone())
                        .collect();
                    let sized: Vec<String> = if disk {
                        members
                            .iter()
                            .map(|l| l.sandbox.container.clone())
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let found = runtime.stats(&running, &sized).unwrap_or_else(|error| {
                        eprintln!("Sandboxes: their figures: {error:#}");
                        HashMap::new()
                    });
                    (members, found)
                })
            })
            .collect();
        calls.into_iter().filter_map(|c| c.join().ok()).collect()
    });
    let mut sandboxes: Vec<wire::SandboxFigures> = read
        .into_iter()
        .flat_map(|(members, found)| {
            members.into_iter().map(move |link| {
                let known = link.known();
                let mut entry = wire::SandboxFigures {
                    name: link.sandbox.name.clone(),
                    state: known.state.into(),
                    ..Default::default()
                };
                if let Some(stats) = found.get(&link.sandbox.container) {
                    if let Some(cpu) = stats.cpu {
                        let of = link.sandbox.cpus.filter(|c| *c > 0.0).unwrap_or(cores);
                        entry.cpu = Some((cpu / of).clamp(0.0, 1.0));
                    }
                    entry.memory = stats.memory;
                    entry.memory_limit = stats.memory_limit;
                    entry.disk = stats.disk;
                }
                entry
            })
        })
        .collect();
    sandboxes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(wire::SandboxStatsList { sandboxes })
}
