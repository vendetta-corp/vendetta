//! `Projects` store implementations (`Local` vs `Coordinated`) and
//! coordinator synchronization.

use super::records::{Change, set_in};
use super::{Saved, announce, forget_cached, publish, read, update_in};
use anyhow::{Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use vendetta_protocol::rpc::{
    coordinator::{
        COORDINATOR_UNREACHABLE, ProjectsSet, ProjectsSync, ProjectsSyncReply, WorkerPlace,
    },
    projects::{Checkout, CheckoutState, HOST, ProjectRecord},
};

/// Checks a place `project_set` may name: this worker, or one of its sandboxes.
fn check_own_place(place: &str) -> Result<()> {
    if place == HOST {
        return Ok(());
    }
    let known = vendetta_people::people::sandboxes::link::links()
        .is_some_and(|links| links.get(place).is_some());
    if !known {
        bail!(
            "{}: no place is named {place}",
            vendetta_protocol::rpc::projects::refusals::PLACE_UNKNOWN
        );
    }
    Ok(())
}

/// Whether this worker joined a coordinator, which then holds the records.
pub fn coordinated() -> bool {
    vendetta_base::enrollment::enrolled()
}

/// Where the records are held. Both keep `projects.json` here and read it;
/// they differ in who may change a record and who runs a project's declared
/// agents.
pub trait Projects {
    /// Sets a record's name or default place: the record as it is now.
    fn set(&self, id: &str, change: &Change) -> Result<ProjectRecord>;
    /// Checks a place `project_set` may name.
    fn check_place(&self, place: &str) -> Result<()>;
    /// Refuses, while the records' holder cannot be reached, a change only
    /// it may make (`project_set`, trusting a project file).
    fn writable(&self) -> Result<()>;
    /// Whether this worker runs project `id`'s declared agents: of all the
    /// workers with a checkout of it, exactly one.
    fn runs_declared(&self, id: &str) -> bool;
}

/// A worker alone: the records are its own.
pub struct Local;

/// A worker joined to a coordinator, which holds the records: changes go
/// there, refused `coordinator_unreachable` while it is down.
pub struct Coordinated;

/// This worker's store.
pub fn store() -> &'static dyn Projects {
    if coordinated() { &Coordinated } else { &Local }
}

impl Projects for Local {
    fn set(&self, id: &str, change: &Change) -> Result<ProjectRecord> {
        let record = set_in(&vendetta_protocol_rt::state_directory(), id, change)?;
        forget_cached();
        publish();
        Ok(record)
    }

    fn check_place(&self, place: &str) -> Result<()> {
        check_own_place(place)
    }

    fn writable(&self) -> Result<()> {
        Ok(())
    }

    fn runs_declared(&self, _id: &str) -> bool {
        true
    }
}

impl Projects for Coordinated {
    fn set(&self, id: &str, change: &Change) -> Result<ProjectRecord> {
        let request = ProjectsSet {
            id: id.into(),
            name: change.name.map(str::to_owned),
            default_place: change.default_place.map(str::to_owned),
        };
        let answer =
            vendetta_base::link::coordinator_call("projects_set", serde_json::to_value(request)?)?;
        let record: ProjectRecord = serde_json::from_value(answer)?;
        update_in(&vendetta_protocol_rt::state_directory(), |saved| {
            match saved
                .projects
                .iter_mut()
                .find(|known| known.id == record.id)
            {
                Some(known) => {
                    known.name = record.name.clone();
                    known.default_place = record.default_place.clone();
                }
                None => saved.projects.push(record.clone()),
            }
            true
        })?;
        forget_cached();
        announce();
        Ok(record)
    }

    fn check_place(&self, place: &str) -> Result<()> {
        if check_own_place(place).is_ok() {
            return Ok(());
        }
        // Another worker's, `WORKER` or `WORKER/SANDBOX`: the coordinator checks it.
        let worker = place.split('/').next().unwrap_or_default();
        let known = read(&vendetta_protocol_rt::state_directory())
            .map(|saved| {
                saved
                    .places
                    .iter()
                    .any(|known| known.place.split('/').next() == Some(worker))
            })
            .unwrap_or(false);
        if !known {
            bail!(
                "{}: no place is named {place}",
                vendetta_protocol::rpc::projects::refusals::PLACE_UNKNOWN
            );
        }
        Ok(())
    }

    fn writable(&self) -> Result<()> {
        ensure!(
            vendetta_base::link::linked(),
            "{COORDINATOR_UNREACHABLE}: the coordinator holds the projects and cannot be reached"
        );
        Ok(())
    }

    fn runs_declared(&self, id: &str) -> bool {
        let Ok(saved) = read(&vendetta_protocol_rt::state_directory()) else {
            return false;
        };
        runs_declared_in(&saved, id, master(&saved).as_deref())
    }
}

/// The name of the Master's worker, when there is one.
fn master(saved: &Saved) -> Option<String> {
    match vendetta_base::enrollment::master_place() {
        vendetta_base::enrollment::MasterPlace::Here => Some(saved.me.clone()),
        vendetta_base::enrollment::MasterPlace::Elsewhere(name) => Some(name),
        _ => None,
    }
}

/// The workers that may run `record`'s declared agents, by name: those with a
/// present checkout of it, none on a host another worker made.
pub(super) fn runners<'a>(saved: &'a Saved, record: &'a ProjectRecord) -> Vec<&'a str> {
    let mut workers: Vec<&str> = record
        .checkouts
        .iter()
        .filter(|checkout| checkout.state == CheckoutState::Present)
        .map(|checkout| {
            if checkout.worker.is_empty() {
                saved.me.as_str()
            } else {
                checkout.place.split('/').next().unwrap_or_default()
            }
        })
        .filter(|worker| !saved.made.iter().any(|made| made == worker))
        .collect();
    workers.sort_unstable();
    workers.dedup();
    workers
}

/// Of `workers`, the one that runs a project's declared agents.
pub(super) fn runner<'a>(workers: &[&'a str], master: Option<&str>) -> Option<&'a str> {
    let masters = workers.iter().find(|worker| Some(**worker) == master);
    masters.or(workers.first()).copied()
}

/// The bindings of every project whose declared agents another worker runs, as
/// last synced, each with that worker's name when it is known.
pub fn bindings_elsewhere() -> Vec<(Option<String>, vendetta_agents::agents::bindings::Declared)> {
    if !coordinated() {
        return Vec::new();
    }
    let Ok(saved) = read(&vendetta_protocol_rt::state_directory()) else {
        return Vec::new();
    };
    let master = master(&saved);
    let mut bound = Vec::new();
    for (id, agents) in &saved.bindings {
        if runs_declared_in(&saved, id, master.as_deref()) {
            continue;
        }
        let record = saved.projects.iter().find(|record| record.id == *id);
        let by = record
            .and_then(|record| runner(&runners(&saved, record), master.as_deref()))
            .filter(|worker| *worker != saved.me)
            .map(str::to_owned);
        let agents = agents.as_array().into_iter().flatten();
        bound.extend(
            agents
                .filter_map(|agent| serde_json::from_value(agent.clone()).ok())
                .map(|agent| (by.clone(), agent)),
        );
    }
    bound
}

/// Of the workers with a present checkout of `id` (this one by `saved.me`),
/// whether this one runs its declared agents: the Master's worker when it
/// has one, else the first by name; never one on a host another worker made.
/// Read from the cache, so it holds while the coordinator is down.
pub(super) fn runs_declared_in(saved: &Saved, id: &str, master: Option<&str>) -> bool {
    let Some(record) = saved.projects.iter().find(|record| record.id == id) else {
        return false;
    };
    if saved.made.contains(&saved.me) {
        return false;
    }
    let mine = record
        .checkouts
        .iter()
        .any(|checkout| checkout.worker.is_empty() && checkout.state == CheckoutState::Present);
    if !mine || saved.me.is_empty() {
        // Not yet told its own name: only the Master's worker, told it is.
        return mine && master.is_some_and(|master| master == saved.me && !master.is_empty());
    }
    runner(&runners(saved, record), master) == Some(saved.me.as_str())
}

/// The workers that are runs, by name, as last synced.
pub fn runs() -> Vec<String> {
    if !coordinated() {
        return Vec::new();
    }
    read(&vendetta_protocol_rt::state_directory())
        .map(|saved| saved.runs)
        .unwrap_or_default()
}

/// The other workers' places, as last synced: none while alone.
pub fn fleet_places() -> Vec<WorkerPlace> {
    if !coordinated() {
        return Vec::new();
    }
    read(&vendetta_protocol_rt::state_directory())
        .map(|saved| saved.places)
        .unwrap_or_default()
}

/// Each project's bindings as the coordinator holds them, by id: none while alone.
pub fn bindings() -> serde_json::Map<String, serde_json::Value> {
    if !coordinated() {
        return serde_json::Map::new();
    }
    read(&vendetta_protocol_rt::state_directory())
        .map(|saved| saved.bindings)
        .unwrap_or_default()
}

/// The workflows each project's file applies, by id, as the coordinator
/// holds them: none while alone.
pub(crate) fn shared_workflows() -> BTreeMap<String, Vec<String>> {
    if !coordinated() {
        return BTreeMap::new();
    }
    read(&vendetta_protocol_rt::state_directory())
        .map(|saved| saved.workflows)
        .unwrap_or_default()
}

/// Sends the workflows project `id`'s file applies to the coordinator, and
/// keeps them as sent.
pub(crate) fn share_workflows(id: &str, workflows: Vec<String>) -> Result<()> {
    let request = vendetta_protocol::rpc::coordinator::ProjectsWorkflows {
        id: id.into(),
        workflows: workflows.clone(),
    };
    vendetta_base::link::coordinator_call("projects_workflows", serde_json::to_value(request)?)?;
    update_in(&vendetta_protocol_rt::state_directory(), |saved| {
        if workflows.is_empty() {
            saved.workflows.remove(id);
        } else {
            saved.workflows.insert(id.into(), workflows);
        }
        true
    })?;
    Ok(())
}

/// This worker's name, as the coordinator last said: empty before then.
pub fn me() -> String {
    read(&vendetta_protocol_rt::state_directory())
        .map(|saved| saved.me)
        .unwrap_or_default()
}

/// This worker's name among a coordinator's, once it was told it.
pub fn name() -> Option<String> {
    coordinated().then(me).filter(|me| !me.is_empty())
}

/// Whether this worker is on a host another one made, as the coordinator last
/// said: nothing a project file declares runs there.
pub fn contained() -> bool {
    coordinated()
        && read(&vendetta_protocol_rt::state_directory())
            .is_ok_and(|saved| saved.made.contains(&saved.me))
}

/// The workers that are [`contained`], by name.
pub fn made() -> Vec<String> {
    read(&vendetta_protocol_rt::state_directory())
        .map(|saved| saved.made)
        .unwrap_or_default()
}

/// Sends project `id`'s bindings to the coordinator, and keeps them as sent.
pub(crate) fn share_bindings(id: &str, agents: Vec<serde_json::Value>) -> Result<()> {
    let request = vendetta_protocol::rpc::coordinator::ProjectsBindings {
        id: id.into(),
        agents: agents.clone(),
    };
    vendetta_base::link::coordinator_call("projects_bindings", serde_json::to_value(request)?)?;
    update_in(&vendetta_protocol_rt::state_directory(), |saved| {
        if agents.is_empty() {
            saved.bindings.remove(id);
        } else {
            saved
                .bindings
                .insert(id.into(), serde_json::Value::Array(agents));
        }
        true
    })?;
    Ok(())
}

vendetta_instance::instance_local! {
    static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
}

/// Asks for a sync at the link's next pass: this worker's records changed,
/// the coordinator's did, or the link came up.
pub fn want_sync() {
    WANTED.store(true, std::sync::atomic::Ordering::Release);
}

/// Whether a sync was asked for since the last time this said so.
pub fn sync_wanted() -> bool {
    WANTED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// The places this worker runs agents on: `host`, and its sandboxes.
fn own_places() -> Vec<WorkerPlace> {
    let mut places = vec![WorkerPlace {
        place: HOST.into(),
        worker: String::new(),
        os: std::env::consts::OS.into(),
        tags: vendetta_base::config::load_current()
            .map(|config| config.worker.tags)
            .unwrap_or_default(),
    }];
    places.extend(
        vendetta_people::people::sandboxes::project_file::places()
            .into_iter()
            .map(|sandbox| WorkerPlace {
                place: sandbox.name,
                worker: String::new(),
                os: sandbox.os,
                tags: sandbox.tags,
            }),
    );
    places
}

/// Files this worker's records with the coordinator's through `call`, and
/// keeps what it answers: every record, the other workers' places, and the
/// project-file trust.
pub fn sync(call: &dyn Fn(&str, serde_json::Value) -> Result<serde_json::Value>) -> Result<()> {
    let dir = vendetta_protocol_rt::state_directory();
    let saved = read(&dir)?;
    let records = saved
        .projects
        .iter()
        .filter(|record| !record.chats)
        .filter_map(|record| {
            let own: Vec<Checkout> = record
                .checkouts
                .iter()
                .filter(|checkout| checkout.worker.is_empty())
                .cloned()
                .collect();
            (!own.is_empty()).then(|| ProjectRecord {
                checkouts: own,
                ..record.clone()
            })
        })
        .collect();
    let request = ProjectsSync {
        records,
        places: own_places(),
        trust: crate::projects::file::trust_shared()?,
    };
    let reply: ProjectsSyncReply =
        serde_json::from_value(call("projects_sync", serde_json::to_value(request)?)?)?;
    let trust = reply.trust.clone();
    let changed = adopt_in(&dir, reply)?;
    let trusted = crate::projects::file::adopt_trust(trust)?;
    if changed {
        forget_cached();
        announce();
    } else if trusted {
        announce();
    }
    Ok(())
}

/// Keeps the coordinator's answer: each record's name and place as it holds
/// them, the other workers' checkouts as it has them, and this worker's own
/// as filed here. A record it no longer holds goes, unless this worker has a
/// checkout of it, which the next sync files. Whether anything changed.
pub(super) fn adopt_in(dir: &Path, reply: ProjectsSyncReply) -> Result<bool> {
    let mut changed = false;
    update_in(dir, |saved| {
        let before = saved.clone();
        let held: BTreeSet<String> = reply.records.iter().map(|r| r.id.clone()).collect();
        saved.projects.retain(|known| {
            known.chats
                || held.contains(&known.id)
                || known.checkouts.iter().any(|c| c.worker.is_empty())
        });
        for theirs in reply.records {
            match saved
                .projects
                .iter_mut()
                .find(|known| known.id == theirs.id)
            {
                Some(known) => {
                    known.name = theirs.name;
                    known.default_place = theirs.default_place;
                    known.created_ms = theirs.created_ms;
                    known
                        .checkouts
                        .retain(|checkout| checkout.worker.is_empty());
                    known.checkouts.extend(
                        theirs
                            .checkouts
                            .into_iter()
                            .filter(|checkout| !checkout.worker.is_empty()),
                    );
                }
                None => saved.projects.push(theirs),
            }
        }
        saved.me = reply.me;
        saved.places = reply.places;
        saved.bindings = reply.bindings;
        saved.workflows = reply.workflows;
        saved.made = reply.made;
        saved.runs = reply.runs;
        changed = *saved != before;
        changed
    })?;
    Ok(changed)
}
