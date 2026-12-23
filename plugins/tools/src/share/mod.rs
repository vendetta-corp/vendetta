//! The owner's skills and MCP servers, shared with the targets they were
//! picked for: the library's skills linked into each target's folder
//! (`deliver`), and its servers reached through the target's gateway socket,
//! which relays to the gateway on the coordinator (`crate::gateway::relay`).
pub mod deliver;

use crate::gateway::{
    Gateway,
    relay::{self, Target},
};
use crate::listen::{Handler, Limits, Listener, Slots, Spot, listen, serve_again, stop_listener};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Each Claude session holds one connection to its gateway for its lifetime.
const LIMITS: Limits = Limits {
    per_target: 16,
    per_person: 64,
    in_all: 256,
};
/// How often the targets' share is looked at again.
pub const REREAD: Duration = Duration::from_secs(3);

/// Desired library skills, gateway bridge path, and manifest revision for [`Sharing::sync`].
pub struct DesiredShare<'a> {
    pub given: &'a [(String, String)],
    pub store: &'a vendetta_library::store::Store,
    pub bridge_path: &'a std::path::Path,
    pub revision: u64,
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
    relay: Option<Listener>,
    /// What its relay says now, and the sessions open on it.
    rules: Option<Arc<relay::Rules>>,
    open: relay::Sessions,
    /// Its sessions through the relay now.
    sessions: Arc<AtomicUsize>,
    pub error: Option<String>,
    /// The folder's revision (`deliver::sync`), which moves whenever its
    /// skills, gateway, or the library's revision do.
    pub revision: Option<u64>,
    /// The digest of its folder's skill names and hashes, and whether
    /// `.mcp.json` names the gateway.
    pub skills: Option<String>,
    pub gateway: Option<bool>,
}

impl Served {
    /// The sessions using the gateway now; counts only.
    pub fn in_use(&self) -> BTreeMap<String, usize> {
        BTreeMap::from([(
            crate::gateway::SERVER.to_owned(),
            self.sessions.load(Ordering::Relaxed),
        )])
    }
}

/// A new connection to the gateway on the coordinator, or on this host.
pub type Connect = Arc<dyn Fn() -> Result<UnixStream> + Send + Sync>;
/// Whether a caller token names a live agent of a target (the worker's
/// `tools_caller`): target, then token.
pub type Callers = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

pub struct Sharing {
    connect: Connect,
    callers: Callers,
    reported: String,
    slots: Arc<Slots>,
}

impl Sharing {
    pub fn new(connect: Connect, callers: Callers) -> Self {
        Self {
            connect,
            callers,
            reported: String::new(),
            slots: Slots::new(LIMITS),
        }
    }

    /// The report of the library's skills and servers for the worker, when
    /// it changed. `failed` is each server's trouble from the gateway, when
    /// this plugin runs it.
    pub fn refresh(
        &mut self,
        skills: &[vendetta_library::entries::ManifestSkill],
        servers: &[String],
        gateway: Option<&Gateway>,
    ) -> Option<Value> {
        let listed = gateway.map(Gateway::listed).unwrap_or_default();
        let failed = gateway.map(|gateway| gateway.failed.lock().unwrap().clone());
        let mcp: Vec<Value> = servers
            .iter()
            .map(|name| {
                let mut item = json!({
                    "id": name, "name": name, "transport": "http",
                    "source": "library", "state": "ok", "reason": null,
                });
                if let Some((_, why)) = failed.as_ref().and_then(|failed| failed.get(name)) {
                    item["state"] = json!("failed");
                    item["reason"] = json!(match why {
                        crate::gateway::http::Outcome::SignIn =>
                            format!("Needs sign-in: `vendetta mcp login {name}`"),
                        crate::gateway::http::Outcome::Confirm =>
                            "Its secrets wait for you: `vendetta secret confirm`".to_owned(),
                        _ => "Couldn't be reached; the tools plugin's log says why".to_owned(),
                    });
                }
                if let Some(tools) = listed.get(name) {
                    item["tools"] = json!(
                        tools
                            .iter()
                            .take(crate::gateway::upstream::MAX_TOOLS)
                            .map(|(tool, _)| tool)
                            .collect::<Vec<_>>()
                    );
                }
                item
            })
            .collect();
        let report = json!({
            "skills": skills
                .iter()
                .map(|skill| json!({
                    "id": skill.name, "name": skill.name, "description": skill.description,
                    "source": "library", "state": "ok", "reason": null,
                }))
                .collect::<Vec<_>>(),
            "mcp": mcp,
        });
        let text = report.to_string();
        (text != self.reported).then(|| {
            self.reported = text;
            report
        })
    }

    /// Brings one target's folder and gateway socket to what is given it.
    /// Returns whether the servers it offers changed from what it offered
    /// before, this plugin's first delivery judged by what is on disk. A
    /// change in its tools alone is told to its sessions, which list them again.
    pub fn sync(
        &self,
        served: &mut Served,
        spot: &Spot,
        target: &Target,
        has_servers: bool,
        desired: DesiredShare<'_>,
    ) -> bool {
        let DesiredShare {
            given,
            store,
            bridge_path,
            revision,
        } = desired;
        let mut changed = false;
        // Its folder removed takes the gateway's socket and what was delivered:
        // both are made again once the folder holding it is there.
        let unserved = served
            .relay
            .as_ref()
            .is_some_and(|listener| !listener.present());
        if unserved || (served.offered.is_some() && !deliver::there(&spot.dir)) {
            if !serve_again(&spot.dir) {
                return false;
            }
            if unserved && let Some(listener) = served.relay.take() {
                stop_listener(listener);
            }
            served.delivered = None;
        }
        // What it may use reaches the sessions it has open at once, and
        // the ones that start later.
        let now = if has_servers {
            target.clone()
        } else {
            Target {
                id: target.id.clone(),
                allow: Vec::new(),
                all: false,
                skip: Vec::new(),
            }
        };
        let rules = served
            .rules
            .get_or_insert_with(|| relay::Rules::new(now.clone()))
            .clone();
        if let Some(generation) = rules.set(&now) {
            served.open.tell(&now, generation);
        }
        let skills: Vec<deliver::Skill> = given
            .iter()
            .map(|(name, hash)| (name.as_str(), hash.as_str()))
            .collect();
        let servers: Vec<&str> = if has_servers {
            vec![crate::gateway::SERVER]
        } else {
            Vec::new()
        };
        let (skill_digest, server_digest) = deliver::digests(&skills, &servers);
        let names: Vec<String> = servers.iter().map(|name| (*name).to_owned()).collect();
        let key = (names, skill_digest, format!("{server_digest}{revision}"));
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
            match deliver::sync(&place, store, &skills, &servers, revision) {
                Ok(synced) => {
                    let now: BTreeSet<String> = key.0.iter().cloned().collect();
                    changed = before.is_some_and(|before| before != now);
                    served.offered = Some(now);
                    served.gateway = Some(has_servers);
                    // Only advance the reported revision and skills digest once
                    // the folder is complete: keeping the last full revision
                    // while skills are missing ensures a single reload when
                    // they land.
                    if synced.missing.is_empty() {
                        served.skills = Some(key.1.clone());
                        served.revision = Some(synced.revision);
                    }
                    // A skill not fetched yet leaves the target unready, so
                    // the next pass delivers it.
                    served.delivered = synced.missing.is_empty().then_some(key);
                    served.error = (!synced.missing.is_empty())
                        .then(|| format!("skills not fetched yet: {}", synced.missing.join(", ")));
                }
                Err(error) => {
                    eprintln!("vendetta-tools: {}: shared: {error:#}", spot.id);
                    served.error = Some(format!("shared: {error:#}"));
                    return false;
                }
            }
        }
        if has_servers {
            if served.relay.is_none() {
                match self.listen_relay(spot, &rules, &served.sessions, &served.open) {
                    Ok(listener) => served.relay = Some(listener),
                    Err(error) => {
                        eprintln!("vendetta-tools: {}: the gateway: {error:#}", spot.id);
                        served.error = Some(format!("gateway: {error:#}"));
                    }
                }
            }
        } else if let Some(listener) = served.relay.take() {
            stop_listener(listener);
        }
        changed
    }

    fn listen_relay(
        &self,
        spot: &Spot,
        rules: &Arc<relay::Rules>,
        sessions: &Arc<AtomicUsize>,
        open: &relay::Sessions,
    ) -> Result<Listener> {
        let (connect, callers, id) = (self.connect.clone(), self.callers.clone(), spot.id.clone());
        let (rules, sessions, open) = (rules.clone(), sessions.clone(), open.clone());
        let handler: Handler = Arc::new(move |stream| {
            sessions.fetch_add(1, Ordering::Relaxed);
            let target_id = rules.get().0.id;
            let confirm = |token: &str| callers(&target_id, token);
            let result = relay::pass(stream, &*connect, &rules, &confirm, &open);
            sessions.fetch_sub(1, Ordering::Relaxed);
            if let Err(error) = result {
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

    /// The target is gone or its plugin ends: its gateway socket stops.
    pub fn stop(served: Served) {
        // Its sessions end with it: a removed target keeps no open one.
        served.open.close();
        if let Some(listener) = served.relay {
            stop_listener(listener);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_library::{File, store::Store};

    #[test]
    fn a_folder_made_again_gets_its_gateway_and_files_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let holder = dir.path().join("shop");
        let spot = Spot {
            id: "sandbox:shop".into(),
            dir: holder.join("tools"),
            inside: holder.join("tools"),
            // SAFETY: getuid has no failure mode.
            uid: unsafe { libc::getuid() },
            owner: String::new(),
        };
        let sharing = Sharing::new(Arc::new(|| anyhow::bail!("unused")), Arc::new(|_, _| false));
        let relay = Target {
            id: spot.id.clone(),
            allow: Vec::new(),
            all: true,
            skip: Vec::new(),
        };
        let mut served = Served::default();
        let sync = |served: &mut Served| {
            let desired = DesiredShare {
                given: &[],
                store: &store,
                bridge_path: std::path::Path::new("/usr/local/bin/vendetta"),
                revision: 1,
            };
            sharing.sync(served, &spot, &relay, true, desired);
        };
        let socket = spot.dir.join(deliver::socket(crate::gateway::SERVER));
        let there = || socket.exists() && deliver::delivered_servers(&spot.dir).is_some();
        sync(&mut served);
        assert!(there(), "{:?}", served.error);
        // Its sandbox removed: nothing is made anew under the removal.
        std::fs::remove_dir_all(&holder).unwrap();
        sync(&mut served);
        assert!(!holder.exists());
        // Remade by its name.
        std::fs::create_dir(&holder).unwrap();
        sync(&mut served);
        assert!(there(), "{:?}", served.error);
        Sharing::stop(served);
        assert!(!socket.exists());
    }

    /// The same for a target given skills alone, which has no socket to miss.
    #[test]
    fn a_folder_made_again_gets_its_skills_again_with_no_server() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let hash = store
            .put(
                &[File {
                    path: "SKILL.md".into(),
                    mode: 0o644,
                    bytes: b"one".to_vec(),
                }],
                None,
            )
            .unwrap();
        let given = [("one".to_owned(), hash)];
        let holder = dir.path().join("shop");
        let spot = Spot {
            id: "sandbox:shop".into(),
            dir: holder.join("tools"),
            inside: holder.join("tools"),
            // SAFETY: getuid has no failure mode.
            uid: unsafe { libc::getuid() },
            owner: String::new(),
        };
        let sharing = Sharing::new(Arc::new(|| anyhow::bail!("unused")), Arc::new(|_, _| false));
        let none = Target {
            id: spot.id.clone(),
            allow: Vec::new(),
            all: false,
            skip: Vec::new(),
        };
        let mut served = Served::default();
        let sync = |served: &mut Served| {
            let desired = DesiredShare {
                given: &given,
                store: &store,
                bridge_path: std::path::Path::new("/usr/local/bin/vendetta"),
                revision: 1,
            };
            sharing.sync(served, &spot, &none, false, desired);
        };
        let place = deliver::Place {
            dir: &spot.dir,
            inside: &spot.inside,
            bridge: std::path::Path::new("/usr/local/bin/vendetta"),
        };
        let skill = place.root().join("skills/one/SKILL.md");
        sync(&mut served);
        assert!(
            served.relay.is_none() && skill.exists(),
            "{:?}",
            served.error
        );
        // Removed as a sandbox's folder is: moved aside first.
        let aside = dir.path().join("removed");
        std::fs::rename(&holder, &aside).unwrap();
        sync(&mut served);
        assert!(!holder.exists());
        std::fs::create_dir(&holder).unwrap();
        sync(&mut served);
        assert!(skill.exists(), "{:?}", served.error);
        Sharing::stop(served);
        // Skills are delivered read-only: writable again, the test's folder goes.
        let moved = aside.join(skill.strip_prefix(&holder).unwrap());
        for copy in [&skill, &moved] {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(copy.parent().unwrap(), mode).unwrap();
        }
    }

    #[test]
    fn unfetched_skill_keeps_last_revision_and_moves_once_when_fetched() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let target_dir = dir.path().join("target");
        let spot = Spot {
            id: "sandbox:demo".into(),
            dir: target_dir.clone(),
            inside: target_dir.clone(),
            uid: 0,
            owner: String::new(),
        };
        let connect: Connect = Arc::new(|| anyhow::bail!("unused"));
        let callers: Callers = Arc::new(|_, _| false);
        let sharing = Sharing::new(connect, callers);
        let relay = Target {
            id: "sandbox:demo".into(),
            allow: Vec::new(),
            all: false,
            skip: Vec::new(),
        };
        let bridge = std::path::Path::new("/usr/local/bin/vendetta");
        let mut served = Served::default();

        let one = store
            .put(
                &[File {
                    path: "SKILL.md".into(),
                    mode: 0o644,
                    bytes: b"one".to_vec(),
                }],
                None,
            )
            .unwrap();
        let given_one = vec![("one".to_owned(), one.clone())];
        sharing.sync(
            &mut served,
            &spot,
            &relay,
            false,
            DesiredShare {
                given: &given_one,
                store: &store,
                bridge_path: bridge,
                revision: 1,
            },
        );
        let first_rev = served.revision.expect("initial sync sets revision");
        assert!(served.error.is_none());

        // Pick a second skill whose hash is not yet in the store: revision stays at `first_rev`.
        let pending_two = vec![File {
            path: "SKILL.md".into(),
            mode: 0o644,
            bytes: b"two".to_vec(),
        }];
        let two_store = Store::new(dir.path().join("other-store"));
        let two_hash = two_store.put(&pending_two, None).unwrap();
        let given_both = vec![
            ("one".to_owned(), one.clone()),
            ("two".to_owned(), two_hash.clone()),
        ];
        sharing.sync(
            &mut served,
            &spot,
            &relay,
            false,
            DesiredShare {
                given: &given_both,
                store: &store,
                bridge_path: bridge,
                revision: 2,
            },
        );
        assert_eq!(
            served.revision,
            Some(first_rev),
            "missing skill must not clear or advance the last delivered revision"
        );
        assert!(served.error.as_deref().is_some_and(|e| e.contains("two")));

        // Once the skill is fetched into the store, sync completes and moves the revision once.
        let fetched_hash = store.put(&pending_two, None).unwrap();
        assert_eq!(fetched_hash, two_hash);
        sharing.sync(
            &mut served,
            &spot,
            &relay,
            false,
            DesiredShare {
                given: &given_both,
                store: &store,
                bridge_path: bridge,
                revision: 2,
            },
        );
        let second_rev = served.revision.expect("completed sync sets revision");
        assert_ne!(second_rev, first_rev);
        assert!(served.error.is_none());

        // A transient sync error also preserves the last delivered revision.
        let blocked = Spot {
            id: "sandbox:demo".into(),
            dir: dir.path().join("blocker"),
            inside: dir.path().join("blocker"),
            uid: 0,
            owner: String::new(),
        };
        std::fs::write(&blocked.dir, b"not a dir").unwrap();
        sharing.sync(
            &mut served,
            &blocked,
            &relay,
            false,
            DesiredShare {
                given: &given_one,
                store: &store,
                bridge_path: bridge,
                revision: 3,
            },
        );
        assert_eq!(served.revision, Some(second_rev));
        assert!(served.error.is_some());
    }
}
