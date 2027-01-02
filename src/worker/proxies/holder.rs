//! This computer serving a proxy for the fleet: while it holds the plugin's
//! grant, its own proxy plugin serves every worker's targets, which the
//! coordinator gives it (`fleet_proxy`), each in a folder under this
//! computer's state (`p/KEY`), and its reports and what those folders hold go
//! back to the coordinator (docs/dev/coordinator-proxies.md). It asks for the
//! Claude proxy's grant with `[plugins.claude-proxy] fleet = true` and a
//! login that can be used; the git proxy's is its plugin's lease.

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vendetta_base::link::{
    Link,
    wire::{Line, Own},
};
use vendetta_base::proxies::{CLAUDE_PLUGIN, GIT_PLUGIN};
use vendetta_coordinator::coordinator::proxies::{
    HELD, Told, fleet_folder, is_git, plugin_of, valid_socket,
};

/// How long the coordinator has for the fleet's targets, as it had its own
/// plugin's.
const ASK: Duration = Duration::from_secs(15);
/// How often the folders are looked at, and whether to ask for the role.
const LOOK: Duration = Duration::from_millis(500);
/// A login that was usable this recently still is: the role is not dropped
/// while its proxy restarts.
const LOGIN_AWAY: Duration = Duration::from_secs(60);

/// The fleet's targets of one plugin, as the coordinator last gave them.
#[derive(Clone)]
struct Fleet {
    epoch: u64,
    targets: Vec<Value>,
    /// The plugin has reported since, so its sockets are bound.
    served: bool,
}

vendetta_instance::instance_local! {
    static FLEET: Mutex<BTreeMap<&'static str, Fleet>> = Mutex::new(BTreeMap::new());
}

/// Whether a target is another computer's view of one: the coordinator's names.
fn fleets(target: &Value) -> bool {
    target["id"]
        .as_str()
        .is_some_and(|id| id.starts_with("worker:"))
}

fn ask(method: &str, epoch: u64, params: Value, hosts: Vec<String>) -> anyhow::Result<Value> {
    let link = vendetta_base::link::link()
        .ok_or_else(|| anyhow::anyhow!("The coordinator is not linked"))?;
    link.lease()?.call(
        "fleet_proxy",
        json!({"method": method, "epoch": epoch, "params": params, "hosts": hosts}),
        ASK,
    )
}

/// The git proxy's hosts, by its table here.
pub fn git_hosts() -> Vec<String> {
    vendetta_base::config::load_current()
        .ok()
        .and_then(|config| {
            let table = config.plugins.get(GIT_PLUGIN)?;
            let settings = table.settings::<toml::Table>().ok()?;
            let hosts = settings.get("hosts")?.as_table()?;
            Some(hosts.keys().cloned().collect())
        })
        .unwrap_or_default()
}

/// The fleet's targets this computer's `plugin` serves, their folders here:
/// none unless it holds the grant, and the last ones while the coordinator
/// does not answer.
pub fn targets(plugin: &'static str) -> Vec<Value> {
    let Some(epoch) = crate::worker::leases::epoch(plugin) else {
        FLEET.lock().unwrap().remove(plugin);
        return Vec::new();
    };
    let (method, hosts) = if plugin == GIT_PLUGIN {
        ("git_targets", git_hosts())
    } else {
        ("proxy_targets", Vec::new())
    };
    match ask(method, epoch, json!({}), hosts) {
        Ok(mut answer) => {
            let targets = match answer["targets"].take() {
                Value::Array(targets) => targets,
                _ => Vec::new(),
            };
            let mut fleet = FLEET.lock().unwrap();
            let served = fleet
                .get(plugin)
                .is_some_and(|fleet| fleet.epoch == epoch && fleet.served);
            let targets = targets.into_iter().filter(fleets).collect();
            fleet.insert(
                plugin,
                Fleet {
                    epoch,
                    targets,
                    served,
                },
            );
        }
        Err(error) => eprintln!("Coordinator proxies: {method}: {error:#}"),
    }
    let state = vendetta_protocol_rt::state_directory();
    let fleet = FLEET.lock().unwrap();
    let Some(fleet) = fleet.get(plugin).filter(|fleet| fleet.epoch == epoch) else {
        return Vec::new();
    };
    fleet
        .targets
        .iter()
        .cloned()
        .map(|mut target| {
            let id = target["id"].as_str().unwrap_or_default();
            target["dir"] = json!(fleet_folder(&state, id));
            target
        })
        .collect()
}

/// `report`, split: this computer's own targets, and the fleet's.
pub fn split(report: Value) -> (Value, Value) {
    let (mut own, mut theirs) = (report.clone(), report);
    if let Some(targets) = own["targets"].as_array_mut() {
        targets.retain(|target| !fleets(target));
    }
    if let Some(targets) = theirs["targets"].as_array_mut() {
        targets.retain(fleets);
    }
    (own, theirs)
}

/// The fleet's part of `plugin`'s report, to the coordinator, which tells
/// each worker its own. Nothing unless this computer holds the grant.
pub fn report(plugin: &'static str, report: Value) -> anyhow::Result<()> {
    let Some(epoch) = crate::worker::leases::epoch(plugin) else {
        return Ok(());
    };
    if let Some(fleet) = FLEET.lock().unwrap().get_mut(plugin) {
        fleet.served = true;
    }
    let method = if plugin == GIT_PLUGIN {
        "git_report"
    } else {
        "proxy_report"
    };
    ask(method, epoch, report, Vec::new()).map(drop)
}

/// `plugin` ended: its sockets went with it.
pub fn ended(plugin: &str) {
    if let Some(fleet) = FLEET.lock().unwrap().get_mut(plugin) {
        fleet.served = false;
    }
}

/// Where this computer's proxy takes a pipe the coordinator opened to
/// `socket` of the wrapped target `target`: none unless it holds that
/// proxy's grant.
pub fn socket(target: &str, socket: &str) -> Option<PathBuf> {
    (valid_socket(socket) && target.starts_with("worker:"))
        .then(|| crate::worker::leases::epoch(plugin_of(socket)))
        .flatten()?;
    Some(fleet_folder(&vendetta_protocol_rt::state_directory(), target).join(socket))
}

/// Whether this computer is set to serve the fleet's Claude login.
fn fleet_wanted() -> bool {
    if vendetta_base::settings::person::is_person() {
        return false;
    }
    vendetta_base::config::load_current()
        .ok()
        .and_then(|config| {
            let table = config.plugins.get(CLAUDE_PLUGIN)?;
            let settings = table.settings::<toml::Table>().ok()?;
            Some(table.enabled && settings.get("fleet")?.as_bool()?)
        })
        .unwrap_or(false)
}

/// One link's part: asks for the Claude proxy's role, and tells the
/// coordinator what the folders hold.
#[derive(Default)]
pub struct Holding {
    looked: Option<Instant>,
    wanted: bool,
    usable_until: Option<Instant>,
    told: BTreeMap<&'static str, (u64, Told)>,
}

impl Holding {
    /// On each pass of the link's loop.
    pub fn tick(&mut self, link: &Arc<Link>) -> anyhow::Result<()> {
        let look = self.looked.is_none_or(|at| at.elapsed() >= LOOK);
        if look {
            self.looked = Some(Instant::now());
            self.wanted = fleet_wanted();
            if !self.wanted {
                self.usable_until = None;
            } else if vendetta_people::claude_proxy::own_login_usable() {
                let away = vendetta_protocol::timer("FLEET_LOGIN", LOGIN_AWAY);
                self.usable_until = Some(Instant::now() + away);
            }
        }
        // Asked for each pass: one not asked for in a while is let go.
        if self
            .usable_until
            .is_some_and(|until| Instant::now() < until)
        {
            crate::worker::leases::gate(CLAUDE_PLUGIN);
        }
        if !look {
            return Ok(());
        }
        let state = vendetta_protocol_rt::state_directory();
        for plugin in HELD {
            let fleet = FLEET.lock().unwrap().get(plugin).cloned();
            let Some(fleet) = fleet.filter(|fleet| {
                fleet.served && crate::worker::leases::epoch(plugin) == Some(fleet.epoch)
            }) else {
                self.told.remove(plugin);
                continue;
            };
            let (epoch, told) = self
                .told
                .entry(plugin)
                .or_insert_with(|| (fleet.epoch, Told::default()));
            if *epoch != fleet.epoch {
                (*epoch, *told) = (fleet.epoch, Told::default());
            }
            let targets = fleet.targets.iter().filter_map(|target| {
                let id = target["id"].as_str()?;
                Some((id.to_owned(), fleet_folder(&state, id)))
            });
            let Some(mut folders) = told.tell(plugin, targets) else {
                continue;
            };
            // Both proxies' may share a folder, each saying its own.
            for folder in &mut folders {
                folder
                    .sockets
                    .retain(|name| is_git(name) == (plugin == GIT_PLUGIN));
                if plugin != GIT_PLUGIN {
                    folder.files = None;
                }
            }
            link.send(&Line::Other(Own::HolderFolders {
                plugin: plugin.to_owned(),
                epoch: fleet.epoch,
                folders,
            }))?;
        }
        Ok(())
    }
}
