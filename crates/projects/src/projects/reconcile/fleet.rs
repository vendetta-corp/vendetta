//! Sandbox declared-agent sync and coordinator fleet handover and
//! placement helpers.

use super::{Reconciler, TELL_AGAIN, agents::listed, launch::closed_since};
use crate::projects::file;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use vendetta_agents::agents::bindings::{self, Declared};

impl Reconciler {
    /// Tells each running sandbox which of its agents a project file
    /// declares, when that changed and every [`TELL_AGAIN`], as its worker
    /// keeps that in memory only.
    pub(super) fn tell_sandboxes(&mut self) {
        let now = Instant::now();
        let running: Vec<String> = self
            .view
            .sandboxes()
            .filter(|(_, _, up)| *up)
            .map(|(_, name, _)| name.to_owned())
            .collect();
        if running.is_empty() {
            return;
        }
        let mut declared = bindings::declared_in_sandboxes();
        for name in running {
            let keys: Vec<String> = declared
                .remove(&name)
                .unwrap_or_default()
                .into_iter()
                .collect();
            let due = match self.told.get(&name) {
                Some((sent, at)) => *sent != keys || now.duration_since(*at) >= TELL_AGAIN,
                None => !keys.is_empty(),
            };
            if !due {
                continue;
            }
            if let Some(link) =
                vendetta_people::people::sandboxes::link::links().and_then(|links| links.get(&name))
                && let Err(error) =
                    vendetta_people::people::sandboxes::project_file::tell_declared(&link, &keys)
            {
                eprintln!("Project files: {name}: declared agents not told: {error:#}");
            }
            // Tried: again once due, whatever came of it.
            self.told.insert(name, (keys, now));
        }
    }

    /// The host's agents and the running sandboxes'.
    pub(super) fn everyone(&self) -> Vec<Value> {
        let mut live: Vec<Value> = self.live.as_deref().cloned().unwrap_or_default();
        live.extend(self.view.live.iter().cloned());
        live.extend(self.fleet_live.iter().cloned());
        live
    }

    /// With a coordinator, bindings move with their project: those of a
    /// project this worker runs, and has none of, are taken up from the
    /// coordinator's, under this worker's root; those of one another worker
    /// runs now, which the coordinator holds, are dropped here (their agents
    /// run on, that worker's to keep); and each changed one is sent up.
    ///
    /// Fails, and takes none up, while this worker's own history can't say
    /// whether one it had for another worker was closed here since.
    pub(super) fn hand_over(&mut self, heartbeat: &vendetta_protocol_rt::Heartbeat) -> Result<()> {
        let Some(me_id) = vendetta_base::enrollment::worker_id() else {
            return Ok(());
        };
        let me = crate::projects::registry::me();
        if me.is_empty() {
            return Ok(());
        }
        let projects = crate::projects::registry::store();
        let shared = crate::projects::registry::bindings();
        let fleet: HashSet<String> = crate::projects::registry::fleet_places()
            .into_iter()
            .map(|place| place.place)
            .collect();
        // Asked once a project: its many checkouts and worktrees share it.
        let runs: std::cell::RefCell<HashMap<String, bool>> = Default::default();
        let runs_declared = |id: &str| {
            *runs
                .borrow_mut()
                .entry(id.to_owned())
                .or_insert_with(|| projects.runs_declared(id))
        };
        let roots: HashMap<String, String> = self
            .roots
            .iter()
            .filter_map(|root| Some((file::project_key(root)?, root.clone())))
            .filter(|(id, _)| runs_declared(id))
            .collect();
        let held = |id: &str| -> Vec<Value> {
            shared
                .get(id)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let key_of = |declared: &Declared| file::project_key(&declared.folder);
        let bound: HashSet<String> = bindings::current()
            .map_err(anyhow::Error::msg)?
            .agents
            .iter()
            .filter_map(key_of)
            .collect();
        let mut taken: HashMap<&str, Vec<Declared>> = HashMap::new();
        for (id, root) in roots.iter().filter(|(id, _)| !bound.contains(*id)) {
            let mut agents: Vec<Declared> = held(id)
                .into_iter()
                .filter_map(|agent| taken_binding(agent, root, &me_id, &me))
                .collect();
            for agent in &mut agents {
                agent.paused = agent.paused || self.closed_here(agent)?;
            }
            taken.insert(id, agents);
        }
        let mut sends: Vec<(String, Vec<Value>)> = Vec::new();
        let handed = bindings::update(|store| {
            store.agents.retain(|declared| match key_of(declared) {
                Some(id) => {
                    roots.contains_key(&id) || !shared.contains_key(&id) || runs_declared(&id)
                }
                None => true,
            });
            for (id, agents) in taken {
                if !(store.agents.iter()).any(|declared| key_of(declared).as_deref() == Some(id)) {
                    store.agents.extend(agents);
                }
            }
            for id in roots.keys() {
                let mine: Vec<Value> = store
                    .agents
                    .iter()
                    .filter(|declared| key_of(declared).as_deref() == Some(id))
                    .filter_map(|declared| shared_binding(declared, &me_id, &me, &fleet))
                    .collect();
                if mine != held(id) {
                    sends.push((id.clone(), mine));
                }
            }
            Ok(())
        });
        if let Err(error) = handed {
            eprintln!("Project files: bindings not handed over: {error:#}");
            return Ok(());
        }
        for (id, agents) in sends {
            if !vendetta_base::link::linked() {
                break;
            }
            heartbeat.beat();
            if let Err(error) = crate::projects::registry::share_bindings(&id, agents) {
                eprintln!("Project files: bindings of {id} not sent: {error:#}");
            }
        }
        Ok(())
    }

    /// Whether the last run of an agent of this worker's own, bound by another
    /// worker until now, was closed: that one never learned it.
    fn closed_here(&mut self, declared: &Declared) -> Result<bool> {
        let Some(conversation) = declared.conversation_key.as_deref().filter(|key| {
            vendetta_protocol::worker_identity(key).is_none()
                && vendetta_protocol::sandbox_identity(key).is_none()
        }) else {
            return Ok(false);
        };
        let (control, _) = self.control()?;
        let history = control.call("list_history", json!({"conversation_key": conversation}))?;
        let entries = history["entries"].as_array().into_iter().flatten();
        Ok({ entries }
            .filter(|entry| entry["conversation_key"] == conversation)
            .any(|entry| closed_since(declared, entry).is_some()))
    }

    /// The other workers' places, and while an agent of ours is placed on
    /// one, their agents as the fleet lists them.
    pub(super) fn fleet_pass(&mut self) {
        self.fleet = crate::projects::registry::fleet_places()
            .into_iter()
            .map(|place| place.place)
            .collect();
        self.fleet_live.clear();
        let placed = !self.fleet.is_empty()
            && bindings::current().is_ok_and(|store| {
                store.agents.iter().any(|agent| {
                    agent.active()
                        && agent
                            .place
                            .as_ref()
                            .is_some_and(|placed| self.fleet.contains(&placed.place))
                })
            });
        if !placed || !vendetta_base::link::linked() {
            return;
        }
        if let Ok(control) = self.routed() {
            self.fleet_live = listed(control)
                .into_iter()
                .filter(|agent| agent.get("worker").is_some())
                .collect();
        }
    }

    /// The other worker a declared agent is placed on, by its place name. One whose
    /// conversation another worker has is there also while the fleet does not name that
    /// worker, as after it left and joined again: it is never resumed here instead.
    pub(super) fn worker_place(&self, declared: &Declared) -> Option<String> {
        let there = || {
            [&declared.conversation_key, &declared.process_key]
                .into_iter()
                .flatten()
                .any(|key| vendetta_protocol::worker_identity(key).is_some())
        };
        declared
            .place
            .as_ref()
            .filter(|placed| self.fleet.contains(&placed.place) || there())
            .map(|placed| placed.place.clone())
    }

    /// Where a declared agent runs away from this worker's host: a sandbox
    /// or another worker, and whether it can be reached now.
    pub(super) fn away(&self, declared: &Declared) -> Option<(String, bool)> {
        if let Some(place) = self.worker_place(declared) {
            let up = self.fleet.contains(&place) && vendetta_base::link::linked();
            return Some((place, up));
        }
        self.view
            .of(declared.root())
            .map(|(name, up)| (name.to_owned(), up))
    }
}

/// A binding as the coordinator keeps it: no folder, its keys wrapped as
/// their worker's, its place by worker name (`me` for this worker's own).
pub(super) fn shared_binding(
    declared: &Declared,
    me_id: &str,
    me: &str,
    fleet: &HashSet<String>,
) -> Option<Value> {
    let mut agent = declared.clone();
    agent.folder = String::new();
    for key in [&mut agent.process_key, &mut agent.conversation_key]
        .into_iter()
        .flatten()
    {
        if vendetta_protocol::worker_identity(key).is_none()
            && let Some(wrapped) = vendetta_protocol::worker_key(me_id, key)
        {
            *key = wrapped;
        }
    }
    if let Some(placed) = &mut agent.place {
        use crate::places::{Place, join, parse, worker_names};
        let workers = worker_names(fleet.iter().map(String::as_str));
        placed.place = match parse(&placed.place, |name| workers.contains(name)) {
            Place::Worker { .. } => placed.place.clone(),
            Place::Own(own) => join(me, own),
        };
    }
    serde_json::to_value(agent).ok()
}

/// A binding the coordinator keeps, as this worker runs it in `folder`:
/// its own keys unwrapped, its own places `host` and its sandboxes'.
pub(super) fn taken_binding(agent: Value, folder: &str, me_id: &str, me: &str) -> Option<Declared> {
    let mut agent: Declared = serde_json::from_value(agent).ok()?;
    agent.folder = folder.to_owned();
    for key in [&mut agent.process_key, &mut agent.conversation_key]
        .into_iter()
        .flatten()
    {
        if let Some((owner, inner)) = vendetta_protocol::worker_identity(key)
            && owner == me_id
        {
            *key = inner.to_owned();
        }
    }
    if let Some(placed) = &mut agent.place
        && let crate::places::Place::Worker { place, .. } =
            crate::places::parse(&placed.place, |name| name == me)
    {
        placed.place = place.to_owned();
    }
    Some(agent)
}
