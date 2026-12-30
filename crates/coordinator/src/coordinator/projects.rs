//! The projects the coordinator holds (#39, docs/dev/coordinator-state.md): every
//! worker's records in one `projects.json`, each checkout named by its
//! worker and that worker's place, each worker's places with their os and
//! tags, and project-file trust by project id. Workers keep a cache
//! (`vendetta_projects::projects::registry`): each sync files the caller's own checkouts
//! and answers every record as the caller names places, its own `host` and
//! sandboxes, another's `WORKER` and `WORKER/SANDBOX` by name.
//!
//! Ids come from content (the origin's URL), so the union of what workers
//! report is safe: a record new to one is the same record on another.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Mutex,
};
use vendetta_projects::projects::registry::{
    Change, change_in, chats_record, free_name_in, taken_over, unused,
};
use vendetta_protocol::rpc::{
    coordinator::{
        ProjectsBindings, ProjectsSet, ProjectsSync, ProjectsSyncReply, ProjectsTrust,
        ProjectsWorkflows, Worker, WorkerPlace,
    },
    projects::{AUTO, CHATS_ID, Checkout, CheckoutState, HOST, ProjectRecord, refusals},
};
use vendetta_protocol_rt::write_private;

const MAX_RECORDS: usize = 2000;
const MAX_CHECKOUTS: usize = 64;
const MAX_PLACES: usize = 64;
const MAX_TRUSTED: usize = 256;
const MAX_BINDINGS: usize = 128;
const MAX_WORKFLOWS: usize = vendetta_projects::workflows::resolve::MAX_APPLIED;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct File {
    /// Checkouts by worker id and that worker's own place; `default_place`
    /// as `ID` or `ID/SANDBOX`.
    #[serde(default)]
    projects: Vec<ProjectRecord>,
    #[serde(default)]
    places: BTreeMap<String, Vec<WorkerPlace>>,
    #[serde(default)]
    trust: Map<String, Value>,
    /// Each project's declared agents' bindings, as its file's worker sent them.
    #[serde(default)]
    bindings: Map<String, Value>,
    /// The workflows each project's file applies, as its file's worker sent them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    workflows: BTreeMap<String, Vec<String>>,
    /// Workers that synced once: only a first sync's trust is taken.
    #[serde(default)]
    synced: BTreeSet<String>,
}

pub struct Projects {
    path: PathBuf,
    file: Mutex<File>,
}

/// How one caller names places: the workers by id and name, and its own
/// sandboxes.
struct View<'a> {
    caller: &'a str,
    workers: &'a [Worker],
    sandboxes: Vec<String>,
}

impl View<'_> {
    fn name(&self, id: &str) -> Option<&str> {
        self.workers
            .iter()
            .find(|worker| worker.id == id)
            .map(|worker| worker.name.as_str())
    }

    /// A stored place (`ID` or `ID/SANDBOX`) as the caller names it.
    fn shown(&self, stored: &str) -> Option<String> {
        let (id, rest) = vendetta_projects::places::split(stored);
        if id == self.caller {
            return Some(rest.to_owned());
        }
        Some(vendetta_projects::places::join(self.name(id)?, rest))
    }

    /// A place as the caller names it, stored: its own `host` and sandboxes,
    /// any worker, itself too, by name. `None` names nothing known.
    fn stored(&self, place: &str) -> Option<String> {
        let id = |name: &str| {
            let worker = self.workers.iter().find(|worker| worker.name == name)?;
            Some(worker.id.as_str())
        };
        let (worker, place) =
            match vendetta_projects::places::parse(place, |name| id(name).is_some()) {
                vendetta_projects::places::Place::Worker { worker, place } => (id(worker)?, place),
                vendetta_projects::places::Place::Own(place) => (self.caller, place),
            };
        let known = worker != self.caller
            || place == HOST
            || self.sandboxes.iter().any(|sandbox| sandbox == place);
        known.then(|| vendetta_projects::places::join(worker, place))
    }

    fn checkout(&self, checkout: &Checkout) -> Option<Checkout> {
        if checkout.worker == self.caller {
            return Some(Checkout {
                worker: String::new(),
                ..checkout.clone()
            });
        }
        let name = self.name(&checkout.worker)?;
        Some(Checkout {
            place: if checkout.place == HOST {
                name.to_owned()
            } else {
                format!("{name}/{}", checkout.place)
            },
            ..checkout.clone()
        })
    }

    fn record(&self, record: &ProjectRecord) -> ProjectRecord {
        ProjectRecord {
            checkouts: record
                .checkouts
                .iter()
                .filter_map(|checkout| self.checkout(checkout))
                .collect(),
            // Set to a worker that is gone, it is none's.
            pinned: record.pinned && self.shown(&record.default_place).is_some(),
            default_place: self
                .shown(&record.default_place)
                .unwrap_or_else(|| HOST.into()),
            ..record.clone()
        }
    }
}

impl Projects {
    /// The id of the one project of this name; none where several have it, or none.
    pub(super) fn id_of(&self, name: &str) -> Option<String> {
        let file = self.file.lock().unwrap();
        let mut named = file.projects.iter().filter(|record| record.name == name);
        let found = match (named.next(), named.next()) {
            (Some(one), None) => Some(one.id.clone()),
            _ => None,
        };
        found.or_else(|| (name == vendetta_protocol::CHATS).then(|| CHATS_ID.to_owned()))
    }

    pub(super) fn has(&self, id: &str) -> bool {
        id == CHATS_ID
            || self
                .file
                .lock()
                .unwrap()
                .projects
                .iter()
                .any(|record| record.id == id)
    }

    /// Refuses a project worker `id` neither has nor can clone.
    pub(super) fn can_start_at(&self, project: &str, id: &str) -> Result<()> {
        let file = self.file.lock().unwrap();
        let there = |record: &ProjectRecord| {
            record.id == project
                && record.checkouts.iter().any(|one| {
                    one.worker == id && one.place == HOST && one.state == CheckoutState::Present
                })
        };
        ensure!(
            project == CHATS_ID || project.starts_with("git:") || file.projects.iter().any(there),
            "{}: The chat's project has no remote to clone it from, and is not on that computer",
            refusals::NO_CHECKOUT
        );
        Ok(())
    }

    pub fn open(path: PathBuf) -> Result<Self> {
        let file = vendetta_protocol_rt::load_json::<File>(&path, super::MAX_STATE)?;
        Ok(Self {
            path,
            file: Mutex::new(file),
        })
    }

    /// A `projects_*` call from worker `caller`: its answer, and whether the
    /// records changed, which the other workers are then told. A caller among
    /// those on hosts another worker `made` files its places alone, and is
    /// given no project's trust or declared agents: it runs no project's file.
    pub fn serve(
        &self,
        workers: &[Worker],
        scheduled: &BTreeSet<String>,
        caller: &str,
        made: &[String],
        method: &str,
        params: Value,
    ) -> Result<(Value, bool)> {
        let contained = made.iter().any(|id| id == caller);
        let mut file = self.file.lock().unwrap();
        let before = file.clone();
        let view = View {
            caller,
            workers,
            sandboxes: file
                .places
                .get(caller)
                .into_iter()
                .flatten()
                .filter(|place| place.place != HOST)
                .map(|place| place.place.clone())
                .collect(),
        };
        let answer = match method {
            "projects_sync" => {
                let mut sync: ProjectsSync = serde_json::from_value(params)?;
                if contained {
                    sync.records.clear();
                    sync.trust.clear();
                    sync.places.retain_mut(short);
                }
                let view = View {
                    sandboxes: sync
                        .places
                        .iter()
                        .filter(|place| place.place != HOST)
                        .map(|place| place.place.clone())
                        .collect(),
                    ..view
                };
                file_sync(&mut file, &view, sync);
                forget_unused(&mut file, scheduled);
                forget_taken_over(&mut file, scheduled);
                let File {
                    projects,
                    workflows,
                    ..
                } = &mut *file;
                workflows.retain(|id, _| projects.iter().any(|record| record.id == *id));
                let mut reply = reply(&file, &view);
                let mut made = made.iter().filter(|id| !contained || *id == caller);
                reply.made = (made.by_ref())
                    .filter_map(|id| Some(view.name(id)?.to_owned()))
                    .collect();
                if contained {
                    reply.trust.clear();
                    // Of its own agents alone.
                    reply.bindings.retain(|_, agents| {
                        if let Value::Array(agents) = agents {
                            agents.retain(|agent| runs_on(agent, caller));
                        }
                        agents.as_array().is_some_and(|agents| !agents.is_empty())
                    });
                }
                serde_json::to_value(reply)?
            }
            "projects_set" => {
                let set: ProjectsSet = serde_json::from_value(params)?;
                let place = match &set.default_place {
                    Some(place) if place == AUTO => Some(place.clone()),
                    Some(place) => Some(view.stored(place).with_context(|| {
                        format!("{}: no place is named {place}", refusals::PLACE_UNKNOWN)
                    })?),
                    None => None,
                };
                let record = change_in(
                    &mut file.projects,
                    &set.id,
                    &Change {
                        name: set.name.as_deref(),
                        default_place: place.as_deref(),
                    },
                )?;
                serde_json::to_value(view.record(&record))?
            }
            "projects_trust" => {
                let trust: ProjectsTrust = serde_json::from_value(params)?;
                ensure!(!trust.id.is_empty(), "projects_trust names a project id");
                match trust.trusted {
                    Some(trusted) => {
                        ensure!(
                            file.trust.contains_key(&trust.id) || file.trust.len() < MAX_TRUSTED,
                            "At most {MAX_TRUSTED} trusted projects"
                        );
                        file.trust.insert(trust.id, trusted);
                    }
                    None => {
                        file.trust.remove(&trust.id);
                    }
                }
                Value::Object(Map::new())
            }
            "projects_bindings" => {
                let bindings: ProjectsBindings = serde_json::from_value(params)?;
                ensure!(
                    file.projects.iter().any(|record| record.id == bindings.id),
                    "{}: no project has the id {}",
                    refusals::UNKNOWN,
                    bindings.id
                );
                ensure!(
                    bindings.agents.len() <= MAX_BINDINGS,
                    "At most {MAX_BINDINGS} declared agents a project"
                );
                if bindings.agents.is_empty() {
                    file.bindings.remove(&bindings.id);
                } else {
                    file.bindings
                        .insert(bindings.id, Value::Array(bindings.agents));
                }
                Value::Object(Map::new())
            }
            "projects_workflows" => {
                let set: ProjectsWorkflows = serde_json::from_value(params)?;
                ensure!(
                    file.projects.iter().any(|record| record.id == set.id),
                    "{}: no project has the id {}",
                    refusals::UNKNOWN,
                    set.id
                );
                ensure!(
                    set.workflows.len() <= MAX_WORKFLOWS
                        && set
                            .workflows
                            .iter()
                            .all(|name| vendetta_base::settings::workflows::valid_name(name)),
                    "At most {MAX_WORKFLOWS} workflow names a project"
                );
                if set.workflows.is_empty() {
                    file.workflows.remove(&set.id);
                } else {
                    file.workflows.insert(set.id, set.workflows);
                }
                Value::Object(Map::new())
            }
            _ => bail!("Unknown method {method} on the coordinator's link"),
        };
        let changed = *file != before;
        if changed {
            write_private(&self.path, &serde_json::to_vec(&*file)?)?;
        }
        Ok((answer, changed))
    }

    /// The record `id`, its checkouts by their workers' ids.
    pub(super) fn record(&self, id: &str) -> Option<ProjectRecord> {
        let file = self.file.lock().unwrap();
        file.projects.iter().find(|record| record.id == id).cloned()
    }

    /// Every one of `workers`' places, by its name.
    pub(super) fn places(&self, workers: &[Worker]) -> Vec<WorkerPlace> {
        let view = View {
            caller: "",
            workers,
            sandboxes: Vec::new(),
        };
        places(&self.file.lock().unwrap(), &view)
    }

    /// The tags worker `id` last said it has; none before its first sync.
    pub(super) fn tags(&self, id: &str) -> Option<Vec<String>> {
        let file = self.file.lock().unwrap();
        let mut places = file.places.get(id)?.iter();
        Some(places.find(|place| place.place == HOST)?.tags.clone())
    }

    /// Drops what a removed worker filed: its checkouts and places.
    pub(crate) fn drop_worker(&self, id: &str) -> Result<()> {
        let mut file = self.file.lock().unwrap();
        let before = file.clone();
        for record in &mut file.projects {
            record.checkouts.retain(|checkout| checkout.worker != id);
        }
        file.places.remove(id);
        file.synced.remove(id);
        if *file != before {
            write_private(&self.path, &serde_json::to_vec(&*file)?)?;
        }
        Ok(())
    }
}

/// Whether a kept binding's agent runs on `worker`.
fn runs_on(agent: &Value, worker: &str) -> bool {
    ["conversation_key", "process_key"].iter().any(|field| {
        agent[*field]
            .as_str()
            .and_then(vendetta_protocol::worker_identity)
            .is_some_and(|(id, _)| id == worker)
    })
}

/// Keeps a contained worker's place by a name a place has, with the system
/// and tags one may have.
fn short(place: &mut WorkerPlace) -> bool {
    if place.os.len() > 32 || !place.os.chars().all(|c| c.is_ascii_alphanumeric()) {
        place.os.clear();
    }
    if vendetta_base::settings::sandboxes::validate_tags("tags", &place.tags).is_err() {
        place.tags.clear();
    }
    place.place == HOST || vendetta_protocol::valid_sandbox_name(&place.place)
}

/// Files a worker's sync: its own checkouts in place of those held, a record
/// new here made (named apart, by default on the place it reported), its
/// places, and at its first sync, its trust where none is held.
fn file_sync(file: &mut File, view: &View, sync: ProjectsSync) {
    let caller = view.caller;
    let mut reported = BTreeSet::new();
    for record in sync
        .records
        .into_iter()
        .filter(|record| !record.chats && record.id != CHATS_ID && !record.id.is_empty())
    {
        let own: Vec<Checkout> = record
            .checkouts
            .iter()
            .filter(|checkout| checkout.worker.is_empty())
            .take(MAX_CHECKOUTS)
            .map(|checkout| Checkout {
                worker: caller.to_owned(),
                ..checkout.clone()
            })
            .collect();
        let held = file.projects.iter().any(|known| known.id == record.id);
        if !held {
            if file.projects.len() >= MAX_RECORDS {
                continue;
            }
            let name = free_name_in(&file.projects, &record.id, &record.name);
            // Its own sandbox that has the project, though a worker, itself
            // too, shares that name.
            let place = &record.default_place;
            let sandbox = view.sandboxes.contains(place)
                && (vendetta_base::project_identity::sandbox_own(&record.id, place)
                    || own.iter().any(|checkout| checkout.place == *place));
            let default_place = if sandbox {
                Some(vendetta_projects::places::join(caller, place))
            } else {
                view.stored(place)
            };
            file.projects.push(ProjectRecord {
                id: record.id.clone(),
                name,
                default_place: default_place.unwrap_or_else(|| caller.to_owned()),
                created_ms: record.created_ms,
                ..ProjectRecord::default()
            });
        }
        reported.insert(record.id.clone());
        if let Some(known) = file.projects.iter_mut().find(|known| known.id == record.id) {
            if record.origin.is_some() {
                known.origin.clone_from(&record.origin);
            }
            known.checkouts.retain(|checkout| checkout.worker != caller);
            known.checkouts.extend(own);
            // Kept by worker, each worker's in the order it reports them: a
            // sync that reports the same checkouts leaves the record as it
            // was. Appended last, two workers' syncs would swap them every
            // time, each a change the other is told of, and syncs again.
            known.checkouts.sort_by(|a, b| a.worker.cmp(&b.worker));
            known.checkouts.truncate(MAX_CHECKOUTS * 4);
        }
    }
    // What it no longer reports, it no longer has.
    for known in &mut file.projects {
        if !reported.contains(&known.id) {
            known.checkouts.retain(|checkout| checkout.worker != caller);
        }
    }
    // A sandbox runs only its own project and what it holds: a default on
    // one of the caller's sandboxes of any other project runs on the caller
    // (`registry::merge_from` alike).
    for known in &mut file.projects {
        let (worker, sandbox) = vendetta_projects::places::split(&known.default_place);
        if worker != caller || sandbox == HOST || sandbox.is_empty() {
            continue;
        }
        let own = vendetta_base::project_identity::sandbox_own(&known.id, sandbox);
        let holds = known
            .checkouts
            .iter()
            .any(|checkout| checkout.worker == caller && checkout.place == sandbox);
        if !own && !holds {
            known.default_place = caller.to_owned();
            known.pinned = false;
        }
    }
    let places: Vec<WorkerPlace> = sync
        .places
        .into_iter()
        .take(MAX_PLACES)
        .map(|place| WorkerPlace {
            worker: String::new(),
            ..place
        })
        .collect();
    file.places.insert(caller.to_owned(), places);
    if file.synced.insert(caller.to_owned()) {
        for (id, trusted) in sync.trust {
            if file.trust.len() >= MAX_TRUSTED {
                break;
            }
            file.trust.entry(id).or_insert(trusted);
        }
    }
}

/// Drops a record nothing points at (`registry::unused`): no worker has a
/// checkout of it and none can clone it, and no trust, declared agents, or
/// schedule (`scheduled`, by project id) names it.
fn forget_unused(file: &mut File, scheduled: &BTreeSet<String>) {
    let File {
        projects,
        trust,
        bindings,
        ..
    } = file;
    projects.retain(|record| {
        !unused(record)
            || trust.contains_key(&record.id)
            || bindings.contains_key(&record.id)
            || scheduled.contains(&record.id)
    });
}

/// Files a take-over by a sandbox of its own (`registry::taken_over`): the
/// record goes unless trust or a schedule names it, or it holds a declared
/// agent the sandbox's project does not (one it holds too moved with it).
fn forget_taken_over(file: &mut File, scheduled: &BTreeSet<String>) {
    let File {
        projects,
        trust,
        bindings,
        ..
    } = file;
    // Each declared agent's id; `None` when one has none, which then keeps.
    let agents = |id: &str| -> Option<BTreeSet<String>> {
        bindings
            .get(id)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|binding| Some(binding.get("id")?.as_str()?.to_owned()))
            .collect()
    };
    let gone = taken_over(projects, &|record, project| {
        trust.contains_key(&record.id)
            || scheduled.contains(&record.id)
            || match (agents(&record.id), agents(&project.id)) {
                (Some(held), Some(moved)) => !held.is_subset(&moved),
                (held, _) => held.is_none_or(|held| !held.is_empty()),
            }
    });
    for id in gone {
        bindings.remove(&id);
    }
}

fn reply(file: &File, view: &View) -> ProjectsSyncReply {
    let mut records: Vec<ProjectRecord> = file
        .projects
        .iter()
        .map(|record| view.record(record))
        .collect();
    if !records.iter().any(|record| record.id == CHATS_ID) {
        records.push(chats_record());
    }
    ProjectsSyncReply {
        me: view.name(view.caller).unwrap_or_default().to_owned(),
        records,
        places: places(file, view),
        trust: file.trust.clone(),
        bindings: file.bindings.clone(),
        workflows: file.workflows.clone(),
        made: Vec::new(),
        runs: view
            .workers
            .iter()
            .filter(|worker| worker.run.is_some())
            .map(|worker| worker.name.clone())
            .collect(),
    }
}

/// Every worker's places but the caller's own.
fn places(file: &File, view: &View) -> Vec<WorkerPlace> {
    file.places
        .iter()
        .filter(|(id, _)| id.as_str() != view.caller)
        .filter_map(|(id, places)| Some((id, view.name(id)?, places)))
        .flat_map(|(id, name, places)| {
            places.iter().map(move |place| WorkerPlace {
                place: if place.place == HOST {
                    name.to_owned()
                } else {
                    format!("{name}/{}", place.place)
                },
                worker: id.clone(),
                ..place.clone()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vendetta_protocol::rpc::projects::CheckoutState;

    fn worker(id: &str, name: &str) -> Worker {
        Worker {
            id: id.into(),
            name: name.into(),
            ..Worker::default()
        }
    }

    fn sync(path: &str) -> Value {
        json!({
            "records": [{"id": "git:git.example.dev/o/api", "name": "api",
                         "checkouts": [{"place": "host", "path": path, "seen_ms": 1}]}],
            "places": [{"place": "host", "os": "linux", "tags": ["gpu"]}],
            "trust": {"git:git.example.dev/o/api": {"trusted_ms": 1}}
        })
    }

    #[test]
    fn a_chat_starts_only_in_a_checkout_that_is_there_and_outside_a_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let projects = Projects::open(dir.path().join("projects.json")).unwrap();
        for (place, state, starts) in [
            (HOST, CheckoutState::Present, true),
            (HOST, CheckoutState::Gone, false),
            ("box", CheckoutState::Present, false),
        ] {
            let record = json!({"id": "local:api", "name": "api", "checkouts": [
                {"worker": "a", "place": place, "path": "/src/api", "state": state, "seen_ms": 1}]});
            projects.file.lock().unwrap().projects = vec![serde_json::from_value(record).unwrap()];
            let can = projects.can_start_at("local:api", "a");
            assert_eq!(can.is_ok(), starts, "{place} {state:?}");
        }
    }

    #[test]
    fn two_workers_syncing_the_same_checkouts_again_change_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let projects = Projects::open(temp.path().join("projects.json")).unwrap();
        let workers = [worker("aaaa", "alpha"), worker("bbbb", "beta")];
        let sync_from = |caller: &str, path: &str| {
            projects
                .serve(
                    &workers,
                    &BTreeSet::new(),
                    caller,
                    &[],
                    "projects_sync",
                    sync(path),
                )
                .unwrap()
                .1
        };
        assert!(sync_from("aaaa", "/a/api"));
        assert!(sync_from("bbbb", "/b/api"));
        // Each told the other of the change and syncs again: nothing changes,
        // so nobody is told again.
        for _ in 0..3 {
            assert!(!sync_from("aaaa", "/a/api"));
            assert!(!sync_from("bbbb", "/b/api"));
        }
        // A real change is still one.
        assert!(sync_from("aaaa", "/a/moved"));
    }

    #[test]
    fn a_contained_worker_is_told_the_bindings_of_its_own_agents_alone() {
        let temp = tempfile::tempdir().unwrap();
        let projects = Projects::open(temp.path().join("projects.json")).unwrap();
        let [alpha, lab] = ["00112233aabbccdd", "ffeeddccbbaa0011"];
        let workers = [worker(alpha, "alpha"), worker(lab, "lab")];
        let serve = |caller: &str, method: &str, params: Value| {
            projects
                .serve(
                    &workers,
                    &BTreeSet::new(),
                    caller,
                    &[lab.to_owned()],
                    method,
                    params,
                )
                .unwrap()
                .0
        };
        serve(alpha, "projects_sync", sync("/a/api"));
        let agent = |id: &str, worker: &str| {
            let own = vendetta_protocol::process_key("b", "claude", 7, "9");
            json!({"id": id, "process_key": vendetta_protocol::worker_key(worker, &own)})
        };
        let id = "git:git.example.dev/o/api";
        serve(
            alpha,
            "projects_bindings",
            json!({"id": id, "agents": [agent("writer", lab), agent("lead", alpha)]}),
        );
        let told = serve(lab, "projects_sync", sync("/l/api"));
        assert_eq!(told["bindings"], json!({id: [agent("writer", lab)]}));
        let told = serve(alpha, "projects_sync", sync("/a/api"));
        assert_eq!(told["bindings"][id].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn a_place_naming_a_worker_is_that_workers_though_a_sandbox_shares_its_name() {
        let workers = [worker("aaaa", "alpha"), worker("bbbb", "beta")];
        let view = View {
            caller: "aaaa",
            workers: &workers,
            sandboxes: vec!["beta".into(), "lab".into()],
        };
        assert_eq!(view.stored("beta").as_deref(), Some("bbbb"));
        assert_eq!(view.stored("beta/gpu").as_deref(), Some("bbbb/gpu"));
        assert_eq!(view.stored("lab").as_deref(), Some("aaaa/lab"));
        assert_eq!(view.stored("host").as_deref(), Some("aaaa"));
        // The caller's own name is its host, and `NAME/SANDBOX` its sandbox.
        assert_eq!(view.stored("alpha").as_deref(), Some("aaaa"));
        assert_eq!(view.stored("alpha/beta").as_deref(), Some("aaaa/beta"));
        assert_eq!(view.stored("alpha/gone"), None);
        assert_eq!(view.stored("gamma/gpu"), None);
        assert_eq!(view.shown("bbbb/gpu").as_deref(), Some("beta/gpu"));
        assert_eq!(view.shown("aaaa/lab").as_deref(), Some("lab"));
        assert_eq!(view.shown("aaaa").as_deref(), Some("host"));
    }

    #[test]
    fn a_new_record_on_a_sandbox_named_as_a_worker_stays_in_that_sandbox() {
        let temp = tempfile::tempdir().unwrap();
        let projects = Projects::open(temp.path().join("projects.json")).unwrap();
        let workers = [worker("aaaa", "alpha"), worker("bbbb", "beta")];
        let record = |id: &str, place: &str| {
            json!({"id": id, "name": id, "default_place": place,
                   "checkouts": [{"place": place, "path": "/work", "seen_ms": 1}]})
        };
        let sync = json!({
            "records": [record("local:alpha:1", "alpha"), record("local:beta:1", "beta"),
                        record("git:git.example.dev/o/api", "alpha")],
            "places": [{"place": "host"}, {"place": "alpha"}, {"place": "beta"}]});
        let nobody = BTreeSet::new();
        (projects.serve(&workers, &nobody, "aaaa", &[], "projects_sync", sync)).unwrap();
        for (id, stored) in [
            ("local:alpha:1", "aaaa/alpha"),
            ("local:beta:1", "aaaa/beta"),
            ("git:git.example.dev/o/api", "aaaa/alpha"),
        ] {
            assert_eq!(projects.record(id).unwrap().default_place, stored);
        }
    }

    /// A sandbox's clone never moves the host's project into it (owner,
    /// 2026-12-13: it stays on the host beside the sandbox's own project);
    /// a default on a sandbox that does not hold the project goes back to
    /// that sandbox's worker.
    #[test]
    fn a_workers_sandbox_cloning_a_record_leaves_its_default_on_the_host() {
        let temp = tempfile::tempdir().unwrap();
        let projects = Projects::open(temp.path().join("projects.json")).unwrap();
        let workers = [worker("aaaa", "alpha"), worker("bbbb", "beta")];
        let serve = |caller: &str, method: &str, args: Value| {
            let (answer, _) = projects
                .serve(&workers, &BTreeSet::new(), caller, &[], method, args)
                .unwrap();
            answer
        };
        let default_seen_by_alpha = || {
            let answer = serve(
                "aaaa",
                "projects_sync",
                json!({"records": [], "places": []}),
            );
            let reply: ProjectsSyncReply = serde_json::from_value(answer).unwrap();
            reply.records[0].default_place.clone()
        };
        let mut cloned = sync("/b/api");
        cloned["records"][0]["checkouts"]
            .as_array_mut()
            .unwrap()
            .push(json!({"place": "lab", "path": "/s/lab/api", "seen_ms": 2}));
        cloned["places"]
            .as_array_mut()
            .unwrap()
            .push(json!({"place": "lab", "os": "linux", "tags": []}));
        serve("bbbb", "projects_sync", sync("/b/api"));
        serve("bbbb", "projects_sync", cloned.clone());
        assert_eq!(default_seen_by_alpha(), "beta");
        // The owner's pick of the sandbox holding it stays.
        serve(
            "aaaa",
            "projects_set",
            json!({"id": "git:git.example.dev/o/api", "default_place": "beta/lab"}),
        );
        serve("bbbb", "projects_sync", cloned);
        assert_eq!(default_seen_by_alpha(), "beta/lab");
        // Once the sandbox holds it no more, it runs on beta's host again.
        let mut gone = sync("/b/api");
        gone["places"]
            .as_array_mut()
            .unwrap()
            .push(json!({"place": "lab", "os": "linux", "tags": []}));
        serve("bbbb", "projects_sync", gone);
        assert_eq!(default_seen_by_alpha(), "beta");
    }

    #[test]
    fn a_files_workflows_reach_every_worker_through_the_sync() {
        let temp = tempfile::tempdir().unwrap();
        let projects = Projects::open(temp.path().join("projects.json")).unwrap();
        let workers = [worker("aaaa", "alpha"), worker("bbbb", "beta")];
        let serve = |caller: &str, method: &str, params: Value| {
            projects.serve(&workers, &BTreeSet::new(), caller, &[], method, params)
        };
        serve("aaaa", "projects_sync", sync("/a/api")).unwrap();
        assert!(
            serve(
                "aaaa",
                "projects_workflows",
                json!({"id": "git:git.example.dev/o/other", "workflows": ["review"]})
            )
            .is_err()
        );
        assert!(
            serve(
                "aaaa",
                "projects_workflows",
                json!({"id": "git:git.example.dev/o/api", "workflows": ["Bad name"]})
            )
            .is_err()
        );
        let (_, changed) = serve(
            "aaaa",
            "projects_workflows",
            json!({"id": "git:git.example.dev/o/api", "workflows": ["review"]}),
        )
        .unwrap();
        assert!(changed);
        let (answer, _) = serve(
            "bbbb",
            "projects_sync",
            json!({"records": [], "places": []}),
        )
        .unwrap();
        let reply: ProjectsSyncReply = serde_json::from_value(answer).unwrap();
        assert_eq!(
            reply.workflows.get("git:git.example.dev/o/api"),
            Some(&vec!["review".to_string()])
        );
        serve(
            "aaaa",
            "projects_workflows",
            json!({"id": "git:git.example.dev/o/api", "workflows": []}),
        )
        .unwrap();
        let (answer, _) = serve(
            "bbbb",
            "projects_sync",
            json!({"records": [], "places": []}),
        )
        .unwrap();
        let reply: ProjectsSyncReply = serde_json::from_value(answer).unwrap();
        assert!(reply.workflows.is_empty());
    }

    #[test]
    fn two_workers_file_one_record_each_naming_places_its_own_way() {
        let temp = tempfile::tempdir().unwrap();
        let projects = Projects::open(temp.path().join("projects.json")).unwrap();
        let workers = [worker("aaaa", "alpha"), worker("bbbb", "beta")];
        let (_, told) = projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "aaaa",
                &[],
                "projects_sync",
                sync("/a/api"),
            )
            .unwrap();
        assert!(told);
        let (answer, _) = projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "bbbb",
                &[],
                "projects_sync",
                sync("/b/api"),
            )
            .unwrap();
        let reply: ProjectsSyncReply = serde_json::from_value(answer).unwrap();
        assert_eq!(reply.me, "beta");
        let api = reply.records.iter().find(|r| r.name == "api").unwrap();
        let places: Vec<(&str, &str, &str)> = api
            .checkouts
            .iter()
            .map(|c| (c.worker.as_str(), c.place.as_str(), c.path.as_str()))
            .collect();
        assert_eq!(
            places,
            [("aaaa", "alpha", "/a/api"), ("", "host", "/b/api")]
        );
        // Made by alpha, so on alpha by default; beta names it so.
        assert_eq!(api.default_place, "alpha");
        assert_eq!(reply.places.len(), 1);
        assert_eq!(
            (reply.places[0].place.as_str(), reply.places[0].tags.clone()),
            ("alpha", vec!["gpu".to_owned()])
        );
        // Only the first sync's trust counts: a removal is not undone.
        assert!(reply.trust.contains_key("git:git.example.dev/o/api"));
        projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "aaaa",
                &[],
                "projects_trust",
                json!({"id": "git:git.example.dev/o/api"}),
            )
            .unwrap();
        let (answer, _) = projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "aaaa",
                &[],
                "projects_sync",
                sync("/a/api"),
            )
            .unwrap();
        let reply: ProjectsSyncReply = serde_json::from_value(answer).unwrap();
        assert!(reply.trust.is_empty());
        // A place set by beta, read back by alpha as its own.
        let (answer, told) = projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "bbbb",
                &[],
                "projects_set",
                json!({"id": "git:git.example.dev/o/api", "default_place": "host", "name": "web"}),
            )
            .unwrap();
        assert!(told);
        assert_eq!(answer["default_place"], "host");
        let (answer, _) = projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "aaaa",
                &[],
                "projects_sync",
                sync("/a/api"),
            )
            .unwrap();
        let reply: ProjectsSyncReply = serde_json::from_value(answer).unwrap();
        let web = reply.records.iter().find(|r| r.name == "web").unwrap();
        assert_eq!(web.default_place, "beta");
        assert!(web.pinned);
        // Auto again: beta stays the place of a launch that names none.
        let auto = json!({"id": "git:git.example.dev/o/api", "default_place": "auto"});
        let (answer, told) = projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "aaaa",
                &[],
                "projects_set",
                auto,
            )
            .unwrap();
        assert!(told);
        assert_eq!(answer["default_place"], "beta");
        assert!(answer["pinned"].is_null(), "{answer}");
        assert!(
            projects
                .serve(
                    &workers,
                    &BTreeSet::new(),
                    "aaaa",
                    &[],
                    "projects_set",
                    json!({"id": "git:git.example.dev/o/api", "default_place": "gamma"}),
                )
                .unwrap_err()
                .to_string()
                .starts_with(refusals::PLACE_UNKNOWN)
        );
        // By the caller's own name, as the coordinator's app names its places: a
        // sandbox named as a worker is still the caller's.
        let mut sandboxes = sync("/a/api");
        for name in ["box", "beta"] {
            let checkout = json!({"place": name, "path": "/work", "seen_ms": 1});
            (sandboxes["records"][0]["checkouts"].as_array_mut().unwrap()).push(checkout);
            (sandboxes["places"].as_array_mut().unwrap()).push(json!({"place": name}));
        }
        let serve = |method: &str, params: Value| {
            projects.serve(&workers, &BTreeSet::new(), "aaaa", &[], method, params)
        };
        serve("projects_sync", sandboxes).unwrap();
        for (place, stored) in [
            ("alpha", "aaaa"),
            ("host", "aaaa"),
            ("alpha/box", "aaaa/box"),
            ("box", "aaaa/box"),
            ("alpha/beta", "aaaa/beta"),
            ("beta", "bbbb"),
            ("beta/gpu", "bbbb/gpu"),
        ] {
            let id = "git:git.example.dev/o/api";
            let set = json!({"id": id, "default_place": place});
            serve("projects_set", set).unwrap();
            assert_eq!(projects.record(id).unwrap().default_place, stored);
        }
        let unknown = json!({"id": "git:git.example.dev/o/api", "default_place": "alpha/gone"});
        let refused = serve("projects_set", unknown).unwrap_err().to_string();
        assert!(refused.starts_with(refusals::PLACE_UNKNOWN), "{refused}");
        // What beta stops reporting it no longer has; a removed worker keeps nothing.
        projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "bbbb",
                &[],
                "projects_sync",
                json!({"records": [], "places": []}),
            )
            .unwrap();
        projects.drop_worker("aaaa").unwrap();
        let file = projects.file.lock().unwrap();
        assert!(file.projects.iter().all(|r| r.checkouts.is_empty()));
        assert!(file.projects.iter().all(|r| {
            r.checkouts
                .iter()
                .all(|c| c.state == CheckoutState::Present)
        }));
    }

    #[test]
    fn a_local_record_no_worker_has_goes_unless_something_names_it() {
        let temp = tempfile::tempdir().unwrap();
        let projects = Projects::open(temp.path().join("projects.json")).unwrap();
        let workers = [worker("aaaa", "alpha")];
        let local = |id: &str| {
            json!({"id": id, "name": "home",
            "checkouts": [{"place": "host", "path": format!("/a/{id}"), "seen_ms": 1}]})
        };
        let ids = [
            "local:host:gone",
            "local:host:trusted",
            "local:host:scheduled",
            "local:host:bound",
        ];
        let all: Vec<Value> = ids.iter().map(|id| local(id)).collect();
        projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "aaaa",
                &[],
                "projects_sync",
                json!({"records": all, "places": [],
                       "trust": {"local:host:trusted": {"trusted_ms": 1}}}),
            )
            .unwrap();
        projects
            .serve(
                &workers,
                &BTreeSet::new(),
                "aaaa",
                &[],
                "projects_bindings",
                json!({"id": "local:host:bound", "agents": [{"name": "a"}]}),
            )
            .unwrap();
        // Its checkouts all go: only what something names stays.
        let scheduled = BTreeSet::from(["local:host:scheduled".to_owned()]);
        projects
            .serve(
                &workers,
                &scheduled,
                "aaaa",
                &[],
                "projects_sync",
                json!({"records": [], "places": []}),
            )
            .unwrap();
        let file = projects.file.lock().unwrap();
        let mut left: Vec<&str> = file.projects.iter().map(|r| r.id.as_str()).collect();
        left.sort_unstable();
        assert_eq!(
            left,
            [
                "local:host:bound",
                "local:host:scheduled",
                "local:host:trusted"
            ]
        );
    }

    #[test]
    fn a_take_over_by_a_sandbox_of_its_own_reaches_the_coordinator() {
        let workers = [worker("aaaa", "alpha")];
        let git = |path: &str| {
            json!({"id": "git:git.example.dev/o/home", "name": "home",
            "checkouts": [{"place": "host", "path": path, "seen_ms": 1}]})
        };
        let own = json!({"id": "local:home:aaaa", "name": "home",
            "checkouts": [{"place": "home", "path": "/s/home/home", "seen_ms": 1}]});
        let places = json!([{"place": "host", "os": "linux", "tags": []},
                            {"place": "home", "os": "linux", "tags": []}]);
        let bind = |projects: &Projects, id: &str, agent: &str| {
            projects
                .serve(
                    &workers,
                    &BTreeSet::new(),
                    "aaaa",
                    &[],
                    "projects_bindings",
                    json!({"id": id, "agents": [{"id": agent}]}),
                )
                .unwrap();
        };
        // `trusted` names the git record; `agent` is its declared agent,
        // the sandbox's project declaring "shopping".
        for (trusted, agent, kept) in [
            (false, "shopping", false),
            (true, "shopping", true),
            (false, "other", true),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let projects = Projects::open(temp.path().join("projects.json")).unwrap();
            let trust = if trusted {
                json!({"git:git.example.dev/o/home": {"trusted_ms": 1}})
            } else {
                json!({})
            };
            projects
                .serve(
                    &workers,
                    &BTreeSet::new(),
                    "aaaa",
                    &[],
                    "projects_sync",
                    json!({"records": [git("/h/home"), own.clone()], "places": places,
                           "trust": trust}),
                )
                .unwrap();
            bind(&projects, "git:git.example.dev/o/home", agent);
            bind(&projects, "local:home:aaaa", "shopping");
            // The folder moved into the sandbox: the git record has no checkout.
            let (_, changed) = projects
                .serve(
                    &workers,
                    &BTreeSet::new(),
                    "aaaa",
                    &[],
                    "projects_sync",
                    json!({"records": [own.clone()], "places": places}),
                )
                .unwrap();
            assert!(changed);
            let file = projects.file.lock().unwrap();
            let name = |id: &str| {
                file.projects
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.name.clone())
            };
            if kept {
                assert_eq!(name("git:git.example.dev/o/home").as_deref(), Some("home"));
                assert_eq!(name("local:home:aaaa").as_deref(), Some("home-2"));
            } else {
                assert_eq!(name("git:git.example.dev/o/home"), None);
                assert_eq!(name("local:home:aaaa").as_deref(), Some("home"));
                assert!(!file.bindings.contains_key("git:git.example.dev/o/home"));
            }
        }
    }
}
