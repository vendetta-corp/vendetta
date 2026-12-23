//! Sandbox declared-agent sync and coordinator fleet handover and
//! placement helpers.

use super::{Reconciler, TELL_AGAIN, agents::listed};
use crate::projects::file;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use vendetta_agents::agents::bindings::{self, Declared};

impl Reconciler {
    /// Tells each running sandbox which of its agents its project file
    /// declares, when that changed and every [`TELL_AGAIN`], as its worker
    /// keeps that in memory only.
    pub(super) fn tell_sandboxes(&mut self) {
        let Ok(store) = bindings::current() else {
            return;
        };
        let now = Instant::now();
        let running: Vec<(String, String)> = self
            .view
            .sandboxes()
            .filter(|(_, _, up)| *up)
            .map(|(folder, name, _)| (folder.to_owned(), name.to_owned()))
            .collect();
        for (folder, name) in running {
            let keys = declared_in(&store, &folder, &name);
            let due = match self.told.get(&name) {
                Some((sent, at)) => {
                    *sent != keys
                        || now.duration_since(*at) >= vendetta_protocol::scaled(TELL_AGAIN)
                }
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
    pub(super) fn hand_over(&mut self, heartbeat: &vendetta_protocol_rt::Heartbeat) {
        let Some(me_id) = vendetta_base::enrollment::worker_id() else {
            return;
        };
        let me = crate::projects::registry::me();
        if me.is_empty() {
            return;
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
        let mut sends: Vec<(String, Vec<Value>)> = Vec::new();
        let handed = bindings::update(|store| {
            let key_of = |declared: &Declared| file::project_key(&declared.folder);
            store.agents.retain(|declared| match key_of(declared) {
                Some(id) => {
                    roots.contains_key(&id) || !shared.contains_key(&id) || runs_declared(&id)
                }
                None => true,
            });
            for (id, root) in &roots {
                if store
                    .agents
                    .iter()
                    .any(|declared| key_of(declared).as_deref() == Some(id))
                {
                    continue;
                }
                let taken: Vec<Declared> = held(id)
                    .into_iter()
                    .filter_map(|agent| taken_binding(agent, root, &me_id, &me))
                    .collect();
                store.agents.extend(taken);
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
            return;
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

    /// The other worker a declared agent is placed on, by its place name.
    pub(super) fn worker_place(&self, declared: &Declared) -> Option<String> {
        declared
            .place
            .as_ref()
            .filter(|placed| self.fleet.contains(&placed.place))
            .map(|placed| placed.place.clone())
    }

    /// Where a declared agent runs away from this worker's host: a sandbox
    /// or another worker, and whether it can be reached now.
    pub(super) fn away(&self, declared: &Declared) -> Option<(String, bool)> {
        if let Some(place) = self.worker_place(declared) {
            return Some((place, vendetta_base::link::linked()));
        }
        self.view
            .of(declared.root())
            .map(|(name, up)| (name.to_owned(), up))
    }
}

/// The sandbox's own keys of what a folder's file declares in sandbox `name`.
pub(super) fn declared_in(store: &bindings::Store, folder: &str, name: &str) -> Vec<String> {
    let mut keys: Vec<String> = store
        .agents
        .iter()
        .filter(|agent| agent.active() && agent.folder == folder)
        .flat_map(|agent| {
            [
                agent.conversation_key.as_deref(),
                agent.process_key.as_deref(),
            ]
        })
        .flatten()
        .filter_map(vendetta_protocol::sandbox_identity)
        .filter(|(sandbox, _)| *sandbox == name)
        .map(|(_, inner)| inner.to_owned())
        .collect();
    keys.sort();
    keys.dedup();
    keys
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
