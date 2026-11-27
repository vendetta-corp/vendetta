//! The admin's skills and MCP servers, shared with the targets the admin
//! picked them for: read and watched here as the admin (`inventory`), never a
//! skill holding secrets (`scan`), copied into each target's plugin folder
//! (`deliver`), and each picked server bridged on the target's own socket,
//! run as the admin (`bridge`).
pub mod bridge;
pub mod deliver;
pub mod inventory;
pub mod oauth;
pub mod reload;
pub mod scan;

use crate::listen::{Handler, Limits, Listener, Slots, Spot, listen, remove_stale, stop_listener};
use anyhow::Result;
use inventory::{Inventory, Paths, Reader, State};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Each Claude session holds one connection per server for its lifetime.
const LIMITS: Limits = Limits {
    per_target: 16,
    per_person: 64,
    in_all: 256,
};
/// How often the admin's skills and servers are read again: unchanged
/// skills cost a look at their folders only.
pub const REREAD: Duration = Duration::from_secs(3);

/// `[plugins.claude-proxy.share]`: where the admin's skills and servers are
/// read, and files the admin cleared after the scan flagged them.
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

/// What the worker picked for one target, by name.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Picked {
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub mcp: Vec<String>,
}

/// One server's bridge on one target: its definition's hash, its socket,
/// and how many connections (one per Claude session using it) are open.
struct Bridged {
    hash: String,
    listener: Listener,
    open: Arc<AtomicUsize>,
}

/// One target's share as served now.
#[derive(Default)]
pub struct Served {
    delivered: Option<(Vec<String>, String, String)>,
    /// The servers its folder offers, as last delivered.
    offered: Option<std::collections::BTreeSet<String>>,
    servers: BTreeMap<String, Bridged>,
    pub error: Option<String>,
}

impl Served {
    /// Each bridged server's open connections: the sessions using it now.
    pub fn in_use(&self) -> BTreeMap<String, usize> {
        self.servers
            .iter()
            .map(|(name, bridged)| (name.clone(), bridged.open.load(Ordering::Relaxed)))
            .collect()
    }
}

/// Counts one connection while it lasts.
struct Open(Arc<AtomicUsize>);

impl Open {
    fn new(open: &Arc<AtomicUsize>) -> Self {
        open.fetch_add(1, Ordering::Relaxed);
        Self(open.clone())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct Sharing {
    /// Servers that would not start, each with the definition's hash then and
    /// why: a changed definition, or a start, clears it.
    failed: Arc<std::sync::Mutex<BTreeMap<String, (String, bridge::Outcome)>>>,
    /// Claude's credentials file, for the admin's sign-ins to HTTP servers.
    store: Arc<oauth::Store>,
    paths: Paths,
    reader: Reader,
    inventory: Arc<RwLock<Inventory>>,
    read_at: Option<Instant>,
    /// [`REREAD`]; `VENDETTA_TEST_SHARE_REREAD_MS` in a test.
    reread: Duration,
    reported: String,
    slots: Arc<Slots>,
    cwd: PathBuf,
}

impl Sharing {
    pub fn new(settings: &Settings, home: &Path, state: &Path, credentials: &Path) -> Self {
        Self {
            failed: Arc::default(),
            store: Arc::new(oauth::Store::new(credentials.to_path_buf())),
            paths: settings.paths(home),
            reader: Reader::default(),
            inventory: Arc::default(),
            read_at: None,
            reread: crate::timer("SHARE_REREAD", REREAD),
            reported: String::new(),
            slots: Slots::new(LIMITS),
            cwd: state.join("claude-proxy/mcp"),
        }
    }

    /// Reads the admin's skills and servers again when due; returns the
    /// report for the worker when what it shows changed.
    pub fn refresh(&mut self) -> Option<Value> {
        if self.read_at.is_some_and(|at| at.elapsed() < self.reread) {
            return None;
        }
        self.read_at = Some(Instant::now());
        let inventory = self.reader.read(&self.paths);
        let mut report = inventory.report();
        {
            let mut failed = self.failed.lock().unwrap();
            failed.retain(|name, (hash, _)| {
                inventory
                    .servers
                    .get(name)
                    .is_some_and(|server| &server.hash == hash)
            });
            for item in report["mcp"].as_array_mut().into_iter().flatten() {
                let why = item["name"]
                    .as_str()
                    .and_then(|name| failed.get(name))
                    .map(|(_, why)| *why);
                if item["state"] == "ok"
                    && let Some(why) = why
                {
                    item["state"] = json!("failed");
                    item["reason"] = json!(match why {
                        bridge::Outcome::SignIn =>
                            "Needs sign-in on your side: sign in to it in your Claude (/mcp)",
                        _ => "Couldn't start on your side; the Claude proxy's log says why",
                    });
                }
            }
        }
        *self.inventory.write().unwrap() = inventory;
        let text = report.to_string();
        (text != self.reported).then(|| {
            self.reported = text;
            report
        })
    }

    /// Brings one target's folder and bridges to what is picked for it.
    /// Returns whether the servers it offers changed from what it offered
    /// before, this plugin's first delivery judged by what is on disk: its
    /// sessions that predate them reload once idle.
    pub fn sync(
        &self,
        served: &mut Served,
        spot: &Spot,
        picked: &Picked,
        bridge_path: &Path,
    ) -> bool {
        let mut changed = false;
        let inventory = self.inventory.read().unwrap();
        let skills: Vec<&inventory::Skill> = picked
            .skills
            .iter()
            .filter_map(|name| inventory.skills.get(name))
            .filter(|skill| skill.state == State::Ok)
            .collect();
        let servers: Vec<&inventory::Server> = picked
            .mcp
            .iter()
            .filter_map(|name| inventory.servers.get(name))
            .filter(|server| server.state == State::Ok)
            .collect();
        let (skill_digest, server_digest) = deliver::digests(&skills, &servers);
        let names: Vec<String> = servers.iter().map(|server| server.name.clone()).collect();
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
                    let now: std::collections::BTreeSet<String> = key.0.iter().cloned().collect();
                    changed = before.is_some_and(|before| before != now);
                    served.offered = Some(now);
                    served.delivered = Some(key);
                    served.error = None;
                }
                Err(error) => {
                    eprintln!("vendetta-claude-proxy: {}: shared: {error:#}", spot.id);
                    served.error = Some(format!("shared: {error:#}"));
                    return false;
                }
            }
        }
        // Bridges: a changed definition restarts its socket, which ends its
        // connections; each target's bridge connects again to the new one.
        let wanted: BTreeMap<String, String> = servers
            .iter()
            .map(|server| (server.name.clone(), server.hash.clone()))
            .collect();
        let stale: Vec<String> = served
            .servers
            .iter()
            .filter(|(name, bridged)| wanted.get(name.as_str()) != Some(&bridged.hash))
            .map(|(name, _)| name.clone())
            .collect();
        for name in stale {
            if let Some(bridged) = served.servers.remove(&name) {
                stop_listener(bridged.listener);
            }
            remove_stale(&spot.dir, &deliver::socket(&name));
        }
        drop(inventory);
        for (name, hash) in wanted {
            if served.servers.contains_key(&name) {
                continue;
            }
            let open = Arc::new(AtomicUsize::new(0));
            match self.bridge(spot, &name, &open) {
                Ok(listener) => {
                    served.servers.insert(
                        name,
                        Bridged {
                            hash,
                            listener,
                            open,
                        },
                    );
                }
                Err(error) => {
                    eprintln!("vendetta-claude-proxy: {}: {name}: {error:#}", spot.id);
                    served.error = Some(format!("{name}: {error:#}"));
                }
            }
        }
        changed
    }

    fn bridge(&self, spot: &Spot, name: &str, open: &Arc<AtomicUsize>) -> Result<Listener> {
        let cwd = self.cwd.join(name);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&cwd)?;
        std::fs::set_permissions(&cwd, std::fs::Permissions::from_mode(0o700))?;
        let inventory = self.inventory.clone();
        let failed = self.failed.clone();
        let store = self.store.clone();
        let (server_name, id) = (name.to_owned(), spot.id.clone());
        let open = open.clone();
        let handler: Handler = Arc::new(move |stream| {
            let _open = Open::new(&open);
            // The definition as it is now, read at each connection.
            let server = inventory.read().unwrap().servers.get(&server_name).cloned();
            let Some(server) = server.filter(|server| server.state == State::Ok) else {
                return;
            };
            let started = |outcome: bridge::Outcome| {
                let mut failed = failed.lock().unwrap();
                if outcome == bridge::Outcome::Started {
                    failed.remove(&server.name);
                } else {
                    failed.insert(server.name.clone(), (server.hash.clone(), outcome));
                }
            };
            if let Err(error) = bridge::serve(stream, &server, &cwd, &store, &started) {
                crate::listen::quiet_error(&format!("{id} {server_name}"), &error);
            }
        });
        listen(spot, &deliver::socket(name), &self.slots, None, handler)
    }

    /// The target is gone or its plugin ends: its bridges stop.
    pub fn stop(served: Served) {
        for (_, bridged) in served.servers {
            stop_listener(bridged.listener);
        }
    }

    /// How many bridges a target serves now.
    pub fn bridges(served: &Served) -> usize {
        served.servers.len()
    }
}
