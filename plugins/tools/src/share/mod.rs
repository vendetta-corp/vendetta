//! The admin's skills and MCP servers, shared with the targets the admin
//! picked them for: read and watched here as the admin (`inventory`), never a
//! skill holding secrets (`scan`), copied into each target's plugin folder
//! (`deliver`), and the picked servers' tools reached through the target's
//! own gateway socket (`crate::gateway`), each server run as the admin
//! (`bridge`).
pub mod added;
pub mod bridge;
pub mod deliver;
pub mod inventory;
pub mod oauth;
pub mod reload;
pub mod scan;

use crate::gateway::{Gate, Gateway};
use crate::listen::{Handler, Limits, Listener, Slots, Spot, listen, remove_stale, stop_listener};
use anyhow::Result;
use inventory::{Inventory, Paths, Reader, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

/// Each Claude session holds one connection to its gateway for its lifetime.
const LIMITS: Limits = Limits {
    per_target: 16,
    per_person: 64,
    in_all: 256,
};
/// How often the admin's skills and servers are read again: unchanged
/// skills cost a look at their folders only.
pub const REREAD: Duration = Duration::from_secs(3);

/// `[plugins.tools]`: where the admin's skills and servers are read, and
/// files the admin cleared after the scan flagged them.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub claude_dir: Option<PathBuf>,
    pub agents_dir: Option<PathBuf>,
    pub claude_json: Option<PathBuf>,
    pub reviewed: Vec<String>,
}

fn expand(path: Option<&Path>, default: &str, home: &Path) -> PathBuf {
    let path = path.unwrap_or(Path::new(default));
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_path_buf(),
    }
}

impl Settings {
    pub fn paths(&self, home: &Path) -> Paths {
        Paths {
            claude_dir: expand(self.claude_dir.as_deref(), "~/.claude", home),
            agents_dir: expand(self.agents_dir.as_deref(), "~/.agents", home),
            claude_json: expand(self.claude_json.as_deref(), "~/.claude.json", home),
            reviewed: self.reviewed.clone(),
        }
    }
}

/// What the worker picked for one target: skills, servers whole (every tool
/// they list, new ones too), and tools one by one (`SERVER/TOOL`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Picked {
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub mcp: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
}

impl Picked {
    /// The servers any of its picks needs listed.
    pub fn servers(&self) -> BTreeSet<String> {
        self.mcp
            .iter()
            .cloned()
            .chain(
                self.tools
                    .iter()
                    .filter_map(|pick| pick.split_once('/').map(|(server, _)| server.to_owned())),
            )
            .collect()
    }
}

/// One target's share as served now.
#[derive(Default)]
pub struct Served {
    delivered: Option<(Vec<String>, String, String)>,
    /// The servers its folder offers, as last delivered.
    offered: Option<BTreeSet<String>>,
    gate: Option<(Listener, Arc<Gate>)>,
    pub error: Option<String>,
}

impl Served {
    /// Each upstream's sessions using it now; counts only.
    pub fn in_use(&self) -> BTreeMap<String, usize> {
        self.gate
            .as_ref()
            .map(|(_, gate)| gate.in_use())
            .unwrap_or_default()
    }
}

pub struct Sharing {
    /// Servers added by hand, and their tokens as last read.
    added: BTreeMap<String, added::Added>,
    pub tokens: added::Tokens,
    /// What the fleet reaches of this gateway, and its socket.
    peers: Arc<Gate>,
    provide: Option<Listener>,
    paths: Paths,
    reader: Reader,
    pub gateway: Arc<Gateway>,
    read_at: Option<Instant>,
    /// [`REREAD`]; `VENDETTA_TEST_SHARE_REREAD_MS` in a test.
    reread: Duration,
    reported: String,
    slots: Arc<Slots>,
}

impl Sharing {
    pub fn new(settings: &Settings, home: &Path, state: &Path, credentials: &Path) -> Self {
        let inventory: Arc<RwLock<Inventory>> = Arc::default();
        Self {
            added: BTreeMap::new(),
            tokens: added::Tokens::default(),
            peers: Gate::new("fleet"),
            provide: None,
            paths: settings.paths(home),
            reader: Reader::default(),
            gateway: Gateway::new(
                inventory,
                Arc::new(oauth::Store::new(credentials.to_path_buf())),
                Arc::default(),
                state,
            ),
            read_at: None,
            reread: crate::timer("SHARE_REREAD", REREAD),
            reported: String::new(),
            slots: Slots::new(LIMITS),
        }
    }

    /// Serves the servers added by hand, their tokens read in the background.
    pub fn add(
        &mut self,
        added: BTreeMap<String, added::Added>,
        stop: Arc<std::sync::atomic::AtomicBool>,
    ) {
        self.tokens = added::Tokens::start(&added, stop);
        self.added = added;
    }

    /// Reads the admin's skills and servers again when due; returns the
    /// report for the worker when what it shows changed.
    pub fn refresh(&mut self) -> Option<Value> {
        let due = self.read_at.is_none_or(|at| at.elapsed() >= self.reread);
        if due {
            self.read_at = Some(Instant::now());
            let mut inventory = self.reader.read(&self.paths);
            // Those added by hand win over a server of the same name in Claude's config.
            for server in added::servers(&self.added, &self.tokens) {
                inventory.servers.insert(server.name.clone(), server);
            }
            *self.gateway.inventory.write().unwrap() = inventory;
        }
        let inventory = self.gateway.inventory.read().unwrap();
        let mut report = inventory.report();
        {
            let mut failed = self.gateway.failed.lock().unwrap();
            failed.retain(|name, (hash, _)| {
                inventory
                    .servers
                    .get(name)
                    .is_some_and(|server| &server.hash == hash)
            });
            let listed = self.gateway.listed();
            for item in report["mcp"].as_array_mut().into_iter().flatten() {
                let Some(name) = item["name"].as_str().map(str::to_owned) else {
                    continue;
                };
                let why = failed.get(&name).map(|(_, why)| *why);
                if item["state"] == "ok"
                    && let Some(why) = why
                {
                    item["state"] = json!("failed");
                    item["reason"] = json!(match why {
                        bridge::Outcome::SignIn =>
                            "Needs sign-in on your side: sign in to it in your Claude (/mcp)",
                        _ => "Couldn't start on your side; the tools plugin's log says why",
                    });
                }
                if let Some(tools) = listed.get(&name) {
                    item["tools"] = json!(
                        tools
                            .iter()
                            .take(crate::gateway::upstream::MAX_TOOLS)
                            .map(|(tool, _)| tool)
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
        drop(inventory);
        // Other gateways' tools and skills, for the pickers.
        report["fleet"] = self.gateway.fleet_report();
        let text = report.to_string();
        (text != self.reported).then(|| {
            self.reported = text;
            report
        })
    }

    /// Keeps every server any target's picks need listed, and the skills
    /// they take from other gateways copied.
    pub fn upkeep(&self, picks: &[&Picked], browse: Option<&[String]>) {
        let wanted: BTreeSet<String> = picks.iter().flat_map(|picked| picked.servers()).collect();
        let skills: BTreeSet<String> = picks
            .iter()
            .flat_map(|picked| picked.skills.iter())
            .filter(|key| crate::gateway::fleet::remote(key).is_some())
            .cloned()
            .collect();
        self.gateway.upkeep(&wanted, &skills, browse);
        if self.provide.is_some() {
            self.peers.set_view(self.gateway.peer_view());
        }
    }

    /// Offers this gateway's own servers and skills to the fleet, on
    /// `tools/provide.sock`, which only this worker joins pipes to: the
    /// first line, `{"from": NAME}`, is the coordinator's.
    pub fn provide(&mut self, state: &Path) -> Result<()> {
        let path = crate::gateway::fleet::provide_socket(state);
        let dir = path.parent().unwrap_or(state).to_path_buf();
        let spot = Spot {
            id: "fleet".into(),
            dir: dir.clone(),
            inside: dir,
            // SAFETY: getuid has no failure mode.
            uid: unsafe { libc::getuid() },
            owner: String::new(),
        };
        let (gate, gateway) = (self.peers.clone(), self.gateway.clone());
        let handler: Handler = Arc::new(move |mut stream| {
            let from = match crate::gateway::fleet::read_header(&mut stream) {
                Ok(header) => header["from"].as_str().unwrap_or("?").to_owned(),
                Err(error) => {
                    crate::listen::quiet_error("fleet", &error);
                    return;
                }
            };
            let peer = gateway.next_peer();
            if let Err(error) =
                crate::gateway::session::serve(stream, gate.clone(), gateway.clone(), Some(peer))
            {
                crate::listen::quiet_error(&format!("fleet {from}"), &error);
            }
        });
        self.provide = Some(listen(&spot, "provide.sock", &self.slots, None, handler)?);
        Ok(())
    }

    /// The plugin ends: the fleet's connections end.
    pub fn stop_providing(&mut self) {
        if let Some(listener) = self.provide.take() {
            self.peers.stop();
            stop_listener(listener);
        }
    }

    /// Brings one target's folder and gateway to what is picked for it.
    /// Returns whether the servers it offers changed from what it offered
    /// before, this plugin's first delivery judged by what is on disk: its
    /// sessions that predate them reload once idle. A change in its tools
    /// alone is told to its sessions, which list them again.
    pub fn sync(
        &self,
        served: &mut Served,
        spot: &Spot,
        picked: &Picked,
        bridge_path: &Path,
    ) -> bool {
        let mut changed = false;
        let inventory = self.gateway.inventory.read().unwrap();
        // Another gateway's skill keeps its name, unless one of this
        // gateway's of that name is picked too: then `NAME-PROVIDER`.
        let remote: Vec<inventory::Skill> = picked
            .skills
            .iter()
            .filter_map(|key| {
                let (name, provider) = crate::gateway::fleet::remote(key)?;
                let mut skill = self.gateway.remote_skill(key)?;
                if picked.skills.iter().any(|other| other == name) {
                    skill.name = format!("{name}-{provider}");
                }
                Some(skill)
            })
            .collect();
        let skills: Vec<&inventory::Skill> = picked
            .skills
            .iter()
            .filter_map(|name| inventory.skills.get(name))
            .filter(|skill| skill.state == State::Ok)
            .chain(remote.iter())
            .collect();
        // The gateway is there while anything of an MCP server is picked.
        let gateway = picked.servers().iter().any(|name| {
            crate::gateway::fleet::remote(name).is_some()
                || inventory
                    .servers
                    .get(name)
                    .is_some_and(|server| server.state == State::Ok)
        });
        let servers: Vec<&str> = if gateway {
            vec![crate::gateway::SERVER]
        } else {
            Vec::new()
        };
        let (skill_digest, server_digest) = deliver::digests(&skills, &servers);
        let names: Vec<String> = servers.iter().map(|name| (*name).to_owned()).collect();
        let key = (names, skill_digest, server_digest);
        if served.delivered.as_ref() != Some(&key) || served.error.is_some() {
            let place = deliver::Place {
                dir: &spot.dir,
                inside: &spot.inside,
                bridge: bridge_path,
            };
            let before = served
                .offered
                .clone()
                .or_else(|| deliver::delivered_servers(&spot.dir));
            match deliver::sync(&place, &skills, &servers) {
                Ok(_) => {
                    let now: BTreeSet<String> = key.0.iter().cloned().collect();
                    changed = before.is_some_and(|before| before != now);
                    served.offered = Some(now);
                    served.delivered = Some(key);
                    served.error = None;
                }
                Err(error) => {
                    eprintln!("vendetta-tools: {}: shared: {error:#}", spot.id);
                    served.error = Some(format!("shared: {error:#}"));
                    return false;
                }
            }
        }
        drop(inventory);
        if gateway {
            if served.gate.is_none() {
                let gate = Gate::new(&spot.id);
                match self.listen_gate(spot, &gate) {
                    Ok(listener) => served.gate = Some((listener, gate)),
                    Err(error) => {
                        eprintln!("vendetta-tools: {}: the gateway: {error:#}", spot.id);
                        served.error = Some(format!("gateway: {error:#}"));
                    }
                }
            }
            if let Some((_, gate)) = &served.gate {
                gate.set_view(self.gateway.view(&spot.id, &picked.mcp, &picked.tools));
            }
        } else if let Some((listener, gate)) = served.gate.take() {
            gate.stop();
            stop_listener(listener);
            remove_stale(&spot.dir, &deliver::socket(crate::gateway::SERVER));
        }
        changed
    }

    fn listen_gate(&self, spot: &Spot, gate: &Arc<Gate>) -> Result<Listener> {
        let (gate, gateway, id) = (gate.clone(), self.gateway.clone(), spot.id.clone());
        let handler: Handler = Arc::new(move |stream| {
            if let Err(error) =
                crate::gateway::session::serve(stream, gate.clone(), gateway.clone(), None)
            {
                crate::listen::quiet_error(&format!("{id} gateway"), &error);
            }
        });
        listen(
            spot,
            &deliver::socket(crate::gateway::SERVER),
            &self.slots,
            None,
            handler,
        )
    }

    /// The target is gone or its plugin ends: its gateway stops.
    pub fn stop(served: Served) {
        if let Some((listener, gate)) = served.gate {
            gate.stop();
            stop_listener(listener);
        }
    }

    /// Whether a target's gateway is served now.
    pub fn bridges(served: &Served) -> usize {
        usize::from(served.gate.is_some())
    }
}
