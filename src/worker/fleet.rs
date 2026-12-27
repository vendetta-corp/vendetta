//! The fleet on a worker: while it is linked to a coordinator, its listings
//! hold every other linked worker's entries too, keys wrapped
//! `worker:ID:inner` and handles of this connection's own, and a call about
//! one of them goes through the coordinator to its worker. Its own entries
//! stay unwrapped. What the coordinator sends back is never passed on again:
//! the coordinator's link is answered with this worker's own entries only
//! (`Control::coordinator_link`), and the fleet's events reach only this
//! worker's subscribers.
//!
//! This worker checks its caller's rights before forwarding, as for its
//! sandboxes' agents; the other worker runs the call as its owner's.

use super::cards::{clean, plain};
use super::one_call::{self, send};
use crate::control::methods::Control;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, atomic::AtomicBool, mpsc::Receiver},
    time::Duration,
};
use vendetta_base::link::{Link, SCHEDULE_TIME, ask, link};
use vendetta_people::people::remote::{
    SECTIONS, Sides, add_named, extend, keys_in, restore_id, sort_history, sort_overview, text,
};
use vendetta_protocol::project_file::{FileStatus, Listing};
use vendetta_protocol::reach::{Asker, NAMES, Reach, reach};
use vendetta_protocol::rpc::coordinator::FleetCall;
use vendetta_protocol::rpc::deletions::DeletedConversation;
use vendetta_protocol::rpc::people::JobKind;
use vendetta_protocol::rpc::plugins::{ListPrompts, Prompts};
use vendetta_protocol::secrets::{Changed, SilentWorker};
use vendetta_protocol::{Event, prompt_worker, worker_identity};
use vendetta_protocol_rt::deadline;

/// What the coordinator's link needs of the control server.
pub struct Hooks {
    /// A connection served as the owner's, without the fleet: for each
    /// channel the coordinator opens.
    pub connect: Box<dyn Fn() -> Result<UnixStream> + Send + Sync>,
    /// This worker's own listing events, to pass on.
    pub events: Mutex<Receiver<Event>>,
    /// Tells this worker's subscribers of another worker's change, and no one else.
    pub deliver: Box<dyn Fn(&Event) + Send + Sync>,
}

use vendetta_base::link::wire::passed_on;

/// What a handle for another worker's agent or entry names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    /// Its wrapped key: a process key for a live agent, a conversation key
    /// for a history entry.
    pub key: String,
    pub history: bool,
}

impl vendetta_people::people::remote::Target for Target {
    const PREFIX: &'static str = "worker";
}

pub type Handles = vendetta_people::people::remote::Handles<Target>;

const LISTING_TIME: Duration = Duration::from_secs(20);
/// How long the coordinator has for its own calls.
const CALL_TIME: Duration = Duration::from_secs(660);

/// Why a call about another worker's agent is refused while this one is not linked.
pub(super) const UNLINKED: &str = "worker_unreachable: its worker is reached through the coordinator, and this host is not linked to it";

/// Whether `args` name another worker's agent or conversation: by a handle of
/// this connection's, or by a wrapped key.
fn names_elsewhere(control: &Control, args: &Value) -> bool {
    args["id"]
        .as_str()
        .is_some_and(|id| control.fleet_target(id).is_some())
        || keys_in(args, NAMES)
            .into_iter()
            .any(|key| worker_identity(key).is_some())
}

/// Refuses `name` by a caller that may not make it of another worker's agent,
/// which takes it as its owner's.
fn may_ask(control: &Control, name: &str, asker: Asker) -> Result<()> {
    match asker {
        Asker::Anyone | Asker::Undeclared => Ok(()),
        Asker::OwnerOrWorker => control.require_owner_or_worker(name),
        Asker::Owner => control.require_owner(name),
    }
}

/// Routes one call, or `None` for this worker to answer alone.
pub fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    if reach(name) == Some(Reach::At) {
        let found = file_worker(control, name, args)?;
        return at_worker(control, name, found.as_ref().unwrap_or(args));
    }
    let Some(link) = link() else {
        // Joined but unlinked: the other workers still show where a project
        // can start, each unreachable.
        if name == "list_projects" && vendetta_projects::projects::registry::coordinated() {
            let mut listing = control.call_inner(name, args.clone())?;
            missing_places(
                &mut listing,
                &unlinked(),
                &vendetta_projects::projects::registry::fleet_places(),
            );
            return Ok(Some(listing));
        }
        if name == "schedule_history" && vendetta_projects::projects::registry::coordinated() {
            return past_runs(control, None, args).map(Some);
        }
        // Another worker's conversation is unknown here, never gone, while
        // this host is of the fleet.
        let elsewhere = match reach(name) {
            Some(Reach::Agent(..) | Reach::Here(_) | Reach::Gap(_)) => {
                names_elsewhere(control, args)
            }
            Some(Reach::Given(_)) => giver(args).is_some(),
            _ => {
                name == "list_history"
                    && !named_elsewhere(args).is_empty()
                    && vendetta_projects::projects::registry::coordinated()
            }
        };
        ensure!(!elsewhere, "{UNLINKED}");
        return Ok(None);
    };
    match name {
        // This worker's own agents alone, as the Resources plugin reads them.
        "list_agents" if args["local"] == true => Ok(None),
        "list_agents" => listing(control, &link, name, args, "agents", false).map(Some),
        // One conversation of this worker's own: no other worker has it, as
        // theirs are all wrapped `worker:ID:…`, so the fleet is not asked.
        "list_history"
            if args["conversation_key"]
                .as_str()
                .is_some_and(|key| worker_identity(key).is_none()) =>
        {
            Ok(None)
        }
        "list_history" if !named_elsewhere(args).is_empty() => {
            named_history(control, &link, args).map(Some)
        }
        // This worker's own keys by list: the coordinator's app asks so for
        // chats another worker may hold under the same key.
        "list_history" if args["conversation_keys"].is_array() => {
            plain_history(control, &link, args).map(Some)
        }
        "list_history" => listing(control, &link, name, args, "entries", true).map(Some),
        "list_sandboxes" => sandboxes(control, &link, args).map(Some),
        "overview" => overview(control, &link, args).map(Some),
        "project_files" => {
            let mut listing = control.call_inner(name, args.clone())?;
            let added = files_elsewhere(fleet(&link, name, &json!({}))).into_iter();
            let added = added.map(serde_json::to_value).collect::<Result<_, _>>()?;
            extend(&mut listing, "files", added);
            Ok(Some(listing))
        }
        "list_projects" => projects(control, &link, args).map(Some),
        "schedule_history" => past_runs(control, Some(&link), args).map(Some),
        "create_agent" => create(control, &link, args),
        "read_final" => final_text(&link, args),
        "launch_options" => options(control, &link, args).map(Some),
        "agent_instructions" if names_elsewhere(control, args) => {
            may_ask(control, name, Asker::Owner)?;
            let mut result = by_keys(control, &link, name, args, &["key"])?;
            if let Some(result) = result.as_mut().and_then(Value::as_object_mut) {
                // Its worker names the agent by its own key.
                result.insert("key".into(), args["key"].clone());
            }
            Ok(result)
        }
        _ => match reach(name) {
            Some(Reach::Agent(names, asker)) if names_elsewhere(control, args) => {
                may_ask(control, name, asker)?;
                if asker == Asker::Undeclared {
                    undeclared(control, &link, name, args)
                } else if names.contains(&"id") {
                    by_id(control, &link, name, args, false)
                } else {
                    by_keys(control, &link, name, args, names)
                }
            }
            Some(Reach::Given(asker)) => match giver(args) {
                Some(worker) => {
                    may_ask(control, name, asker)?;
                    send(&link, on_worker(worker, name, args.clone())).map(Some)
                }
                None => Ok(None),
            },
            Some(Reach::Here(why)) if names_elsewhere(control, args) => {
                bail!("worker_unsupported: {name} is for this worker's own agents: {why}")
            }
            Some(Reach::Gap(_)) if names_elsewhere(control, args) => {
                bail!("worker_unsupported: {name} does not reach another worker's agents yet")
            }
            _ => Ok(None),
        },
    }
}

/// `name` on the worker `at` names, for the owner only, or an agent in their
/// place where both workers' `[owner] agents_may` lets it; `None` for this
/// worker, which it may name too. Of its jobs this worker's agents read those
/// a launch starts there, to follow their own; the rest are the owner's.
fn at_worker(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    let at = args["at"].as_str().unwrap_or_default();
    if at.is_empty() {
        return Ok(None);
    }
    ensure!(
        args["person"].is_null(),
        "worker_unsupported: people are their own worker's: {name} takes a person or a worker"
    );
    if at == vendetta_projects::projects::registry::me() {
        return Ok(None);
    }
    let mut for_agent = false;
    if name != "jobs"
        && let Err(refused) = may_ask(control, name, Asker::Owner)
    {
        ensure!(control.delegated(name)?, refused);
        for_agent = true;
    }
    let link = link().with_context(|| {
        format!(
            "{}: {at} is another worker, and the coordinator cannot be reached",
            vendetta_protocol::rpc::coordinator::COORDINATOR_UNREACHABLE
        )
    })?;
    let mut params = args.clone();
    if let Some(params) = params.as_object_mut() {
        params.remove("at");
    }
    let known = super::coordinator::workers().workers;
    // One it does not know is the coordinator's to refuse.
    if name == "adopt_declared" && known.iter().any(|worker| worker.name == at) {
        let named = text(args, "agent");
        let handle = control.fleet_target(named).map(|target| target.key);
        let there = worker_identity(handle.as_deref().unwrap_or(named))
            .filter(|(id, _)| known.iter().any(|one| one.id == *id && one.name == at))
            .with_context(|| {
                format!("worker_unsupported: {at} runs this file, and binds only an agent it runs")
            })?;
        params["agent"] = json!(there.1);
    }
    let call = on_worker(at, name, params);
    let mut answer = match for_agent {
        true => one_call::send_for_agent(&link, call)?,
        false => send(&link, call)?,
    };
    if may_ask(control, name, Asker::Owner).is_err()
        && let Some(jobs) = answer["jobs"].as_array_mut()
    {
        // A run, a clone, or a container, each for nobody else.
        let launched = [
            JobKind::HostCreate,
            JobKind::ProjectClone,
            JobKind::ProjectCreate,
        ]
        .map(|kind| json!(kind));
        jobs.retain(|job| launched.contains(&job["kind"]) && text(job, "person").is_empty());
    }
    Ok(Some(answer))
}

/// `args` of a project file's call that names no worker, with the other worker
/// that alone runs a file of its folder; `None` when this one does, or nobody.
/// Refused when several do, and when a worker that does not answer may.
fn file_worker(control: &Control, name: &str, args: &Value) -> Result<Option<Value>> {
    use vendetta_projects::projects::{file, registry};
    let folder = text(args, "folder");
    if !matches!(
        name,
        "adopt_declared" | "approve_project_item" | "start_declared" | "trust_project"
    ) || folder.is_empty()
        || !text(args, "at").is_empty()
        || !registry::coordinated()
        || registry::contained()
    {
        return Ok(None);
    }
    // Anyone else asks of this worker's own, as the call's own rule lets.
    if may_ask(control, name, Asker::Owner).is_err() {
        return Ok(None);
    }
    let (mut files, mut silent) = match link() {
        Some(link) => {
            let asked = asked(&link, "project_files", &json!({}));
            let silent = asked.unanswered.into_iter().map(|worker| worker.name);
            (files_elsewhere(asked.answered), silent.collect::<Vec<_>>())
        }
        None => (
            Vec::new(),
            enrolled().into_iter().map(|(_, name)| name).collect(),
        ),
    };
    // A made host runs none, whether it answers or not.
    let made = registry::made();
    silent.retain(|worker| !made.contains(worker));
    files.extend(file::listing().files);
    files.retain(|file| file.folder == folder);
    // One of this worker's own is still unnamed before its first sync.
    let mut run: Vec<String> = files
        .into_iter()
        .map(|file| file.worker.unwrap_or_default())
        .collect();
    run.sort();
    silent.sort();
    ensure!(
        run.len() < 2,
        "ambiguous: {} each run a vendetta.toml in {folder}; name one as at",
        run.join(" and ")
    );
    ensure!(
        silent.is_empty(),
        "worker_unreachable: {} did not answer, and may run a vendetta.toml in {folder}; name the file's worker as at",
        silent.join(" and ")
    );
    Ok(run.into_iter().next().map(|worker| {
        let mut args = args.clone();
        args["at"] = json!(worker);
        args
    }))
}

/// The project files the other workers `answered` with, each with its worker
/// and its agents' keys and places as this worker names them. One worker runs
/// a project's, so none is this worker's too.
fn files_elsewhere(answered: Vec<(String, String, Value)>) -> Vec<FileStatus> {
    let me = vendetta_base::enrollment::worker_id();
    let known = super::coordinator::workers().workers;
    let names: Vec<String> = known.into_iter().map(|worker| worker.name).collect();
    let own_name = vendetta_projects::projects::registry::me();
    let mut files = Vec::new();
    for (_, worker, result) in answered {
        let Ok(listed) = serde_json::from_value::<Listing>(result) else {
            continue;
        };
        for mut file in listed.files {
            let pending = file.pending.iter_mut();
            let pending = pending.filter_map(|item| item.agent.as_mut());
            for agent in file.agents.iter_mut().chain(pending) {
                if let Some(key) = &mut agent.conversation_key
                    && let Some((id, own)) = worker_identity(key)
                    && Some(id) == me.as_deref()
                {
                    *key = own.to_owned();
                }
                if let Some(place) = &mut agent.place {
                    *place = placed(place, &worker, &own_name, &names);
                }
            }
            file.worker = Some(worker.clone());
            files.push(file);
        }
    }
    files
}

/// `place` as `by` names it, as the worker `me` does: `by`'s own host and
/// sandboxes are on `by`, another worker's as they are, and `me`'s its own.
fn placed(place: &str, by: &str, me: &str, workers: &[String]) -> String {
    use vendetta_protocol::rpc::projects::HOST;
    let (first, inside) = match place.split_once('/') {
        Some((first, inside)) => (first, Some(inside)),
        None => (place, None),
    };
    if place == HOST {
        by.to_owned()
    } else if first == me {
        inside.unwrap_or(HOST).to_owned()
    } else if workers.iter().any(|worker| worker == first) {
        place.to_owned()
    } else {
        format!("{by}/{place}")
    }
}

/// The worker that gave the id of the prompt `args` name, when not this one.
fn giver(args: &Value) -> Option<&str> {
    Some(prompt_worker(args["prompt"].as_str()?)?.0)
}

/// `method` on `worker`, named by its id or name: about what that worker itself
/// has, or gave an id.
fn on_worker(worker: &str, method: &str, params: Value) -> FleetCall {
    FleetCall {
        method: method.to_owned(),
        params,
        worker: Some(worker.to_owned()),
        ..Default::default()
    }
}

/// `method` on the worker that runs the agent `key` names.
fn on_agent(key: &str, method: &str, params: Value) -> FleetCall {
    FleetCall {
        method: method.to_owned(),
        params,
        key: Some(key.to_owned()),
        ..Default::default()
    }
}

/// Who speaks in `call`, for one with words for an agent: this worker's to say,
/// as for its sandboxes' agents, and `claimed` only as it lets a caller claim.
fn signed(control: &mut Control, claimed: Option<Value>, mut call: FleetCall) -> Result<FleetCall> {
    if one_call::speaks(&call.method) {
        call.origin = Some(serde_json::from_value(
            control.origin_for_sandbox(claimed)?,
        )?);
    }
    Ok(call)
}

/// Whether another worker's answer says this one's caller may never ask it.
fn not_its_to_ask(error: &anyhow::Error) -> bool {
    let said = format!("{error:#}");
    [
        "owner_only",
        vendetta_protocol::rpc::hosts::PROVISIONED_HOST,
    ]
    .iter()
    .any(|code| said.contains(&format!("{code}: ")))
}

/// `prompts`: a conversation's of the worker that runs it, those named by id
/// each of the worker it was sent to, and otherwise this worker's own, which
/// `local` lists. One whose worker cannot be asked is `unanswered`, never left
/// out as though that worker had forgotten it.
pub fn prompts(
    mut args: ListPrompts,
    local: impl FnOnce(&ListPrompts) -> Prompts,
) -> Result<Prompts> {
    if let Some((worker, _)) = args.conversation_key.as_deref().and_then(worker_identity) {
        let link = link().context(UNLINKED)?;
        let answer = send(
            &link,
            on_worker(worker, "prompts", serde_json::to_value(&args)?),
        )?;
        return Ok(serde_json::from_value(answer)?);
    }
    let mut elsewhere: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(ids) = &mut args.prompts {
        ids.retain(|id| match prompt_worker(id) {
            Some((worker, _)) => {
                let theirs = elsewhere.entry(worker.to_owned()).or_default();
                theirs.push(id.clone());
                false
            }
            None => true,
        });
    }
    let mut listed = local(&args);
    let link = link();
    let answers: Vec<(String, Vec<String>, Result<Prompts>)> = std::thread::scope(|scope| {
        let asked: Vec<_> = elsewhere
            .into_iter()
            .map(|(worker, ids)| {
                let link = link.clone();
                vendetta_instance::scoped(scope, move || {
                    let answer = link.context(UNLINKED).and_then(|link| {
                        let asked = json!({"prompts": ids});
                        let answer = send(&link, on_worker(&worker, "prompts", asked))?;
                        Ok(serde_json::from_value(answer)?)
                    });
                    (worker, ids, answer)
                })
            })
            .collect();
        asked
            .into_iter()
            .filter_map(|ask| ask.join().ok())
            .collect()
    });
    for (worker, ids, answer) in answers {
        match answer {
            Ok(theirs) => {
                listed.prompts.extend(theirs.prompts);
                listed.unanswered.extend(theirs.unanswered);
            }
            // Never to be answered: this worker may not follow it.
            Err(error) if not_its_to_ask(&error) => {}
            // Nor this: that worker left the fleet, as a run that ended does.
            Err(_) if !super::coordinator::enrolled_with(&worker) => {}
            Err(_) => listed.unanswered.extend(ids),
        }
    }
    Ok(listed)
}

/// `key` as this worker has it, where it names one of its own as others do.
fn own_key(key: &str) -> Option<&str> {
    let (worker, own) = worker_identity(key)?;
    (vendetta_base::enrollment::worker_id().as_deref() == Some(worker)).then_some(own)
}

/// Cancels the alert `args` name on the worker that set it, or `None` for
/// this worker's own: another's has the number this worker's listing gave it,
/// so the one that listed it says which of its own that is. An agent cancels
/// only its own.
pub fn cancel_alert(control: &mut Control, args: &Value) -> Result<Option<Value>> {
    let Some(id) = args["id"].as_u64().filter(|id| id & ELSEWHERE != 0) else {
        return Ok(None);
    };
    let refused = may_ask(control, "cancel_alert", Asker::OwnerOrWorker).err();
    let agent = match &refused {
        Some(_) => control.launcher()?,
        None => None,
    };
    let link = link().context(UNLINKED)?;
    let asked = asked(&link, "alerts", &json!({}));
    let found = asked.answered.iter().find_map(|(worker, _, listed)| {
        let mut alerts = listed["alerts"].as_array()?.iter();
        let number = |alert: &Value| alert["id"].as_u64();
        let alert =
            alerts.find(|alert| number(alert).is_some_and(|own| alert_id(worker, own) == id))?;
        Some((worker, number(alert)?, alert["conversation_key"].as_str()))
    });
    if let Some(refused) = refused {
        let its = found
            .and_then(|(.., key)| key)
            .map(|key| own_key(key).unwrap_or(key));
        ensure!(agent.is_some() && its == agent.as_deref(), refused);
    }
    let Some((worker, own, _)) = found else {
        let answered = |id: &str| asked.answered.iter().any(|(worker, ..)| worker == id);
        let known = super::coordinator::workers().workers;
        let mut silent = known
            .iter()
            .filter(|worker| alert_id(&worker.id, id) == id && !answered(&worker.id));
        let Some(worker) = silent.next() else {
            bail!("No alert {id} is waiting");
        };
        let why = asked
            .unanswered
            .iter()
            .find(|silent| silent.id == worker.id);
        let why = why.map_or("Not linked to the coordinator now", |silent| &silent.why);
        bail!("worker_unreachable: {}: {why}", worker.name);
    };
    let mut cancelled = send(&link, on_worker(worker, "cancel_alert", json!({"id": own})))?;
    cancelled["id"] = json!(id);
    Ok(Some(cancelled))
}

/// This worker's alerts with every other linked worker's: theirs keyed to
/// their agents' wrapped conversations, each id made this listing's own so
/// none meets another worker's. Without the coordinator, this worker's alone.
pub fn alerts(local: Value) -> Value {
    numbered(local, "alerts", "alerts")
}

/// This worker's notifications with every other linked worker's, numbered
/// as [`alerts`]: for the coordinator's relayed ntfy, which delivers them
/// all. A worker's own plugins and HUD read only its own.
pub fn notifications(local: Value) -> Value {
    numbered(local, "notifications", "notifications")
}

/// Files the other linked workers' new notes for their agents' chats among
/// this worker's own, under their wrapped keys. The first read of a worker
/// only takes its newest number: what it wrote before is not news, and
/// numbers that went back, as after its restart, begin again the same way.
/// A linked worker that did not answer is asked again soon.
pub fn take_notes() {
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicU64, Ordering},
    };
    use vendetta_agents::agents::annotations;
    vendetta_instance::instance_local! {
        static ASKED: AtomicU64 = AtomicU64::new(0);
    }
    vendetta_instance::instance_local! {
        /// Each worker's newest note filed, and the ask that told of it.
        static SEEN: Mutex<BTreeMap<String, (u64, u64)>> = const { Mutex::new(BTreeMap::new()) };
    }
    let Some(link) = link() else {
        return;
    };
    // Asked with nothing held: callers never wait for each other's answers,
    // and one that comes after a later ask's is dropped.
    let ask = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    let answered = match listed(&link, "agent_notes", &json!({})) {
        Ok((answered, failed)) => {
            if !failed.is_empty() {
                super::coordinator::want_notes();
            }
            answered
        }
        Err(_) => {
            super::coordinator::want_notes();
            return;
        }
    };
    let mut seen = SEEN.lock().unwrap();
    for (id, _, result) in answered {
        // Read one by one: a note whose key names no agent of its worker's
        // (null, once wrapped) hides none of the others.
        let notes = result["notes"].as_array().cloned().unwrap_or_default();
        let number = |note: &Value| note["id"].as_u64().unwrap_or(0);
        let newest = notes.iter().map(number).max().unwrap_or(0);
        let last = seen.get(&id).copied();
        if last.is_some_and(|(asked, _)| asked > ask) {
            continue;
        }
        seen.insert(id.clone(), (ask, newest));
        let Some(after) = last.map(|(_, note)| note).filter(|last| *last <= newest) else {
            continue;
        };
        for note in notes.iter().filter(|note| number(note) > after) {
            let (key, said) = (text(note, "conversation_key"), text(note, "text"));
            if worker_identity(key).is_some_and(|(worker, _)| worker == id)
                && annotations::one_line(said)
            {
                annotations::note(None, key, said);
            }
        }
    }
}

fn numbered(mut local: Value, method: &str, list: &str) -> Value {
    let Some(link) = link() else {
        return local;
    };
    let mut added = Vec::new();
    for (id, _, result) in fleet(&link, method, &json!({})) {
        for mut entry in result[list].as_array().cloned().unwrap_or_default() {
            let Some(own) = entry["id"].as_u64() else {
                continue;
            };
            entry["id"] = json!(alert_id(&id, own));
            entry["worker"] = json!(id);
            // Set there for an agent of this worker's.
            if let Some(own) = entry["conversation_key"].as_str().and_then(own_key) {
                entry["conversation_key"] = json!(own);
            }
            added.push(entry);
        }
    }
    extend(&mut local, list, added);
    local
}

/// The entries of `value`'s `list` that are objects: another worker writes them
/// as it likes, and a field set on anything else panics.
fn objects(value: &Value, list: &str) -> Vec<Value> {
    let entries = value[list].as_array().cloned().unwrap_or_default();
    entries.into_iter().filter(Value::is_object).collect()
}

/// This worker's Live Activities with every other linked worker's: an
/// agent's named by its wrapped conversation, any other's by its worker too.
pub fn live(mut local: Value) -> Value {
    let Some(link) = link() else {
        return local;
    };
    let mut added = Vec::new();
    for (id, _, result) in fleet(&link, "live", &json!({})) {
        for mut activity in objects(&result, "activities") {
            let own = text(&activity, "id").to_owned();
            activity["id"] = json!(match activity["conversation_key"].as_str() {
                Some(key) if own.starts_with("agent:") => format!("agent:{key}"),
                _ => format!("{own}:{id}"),
            });
            activity["worker"] = json!(id);
            added.push(activity);
        }
    }
    extend(&mut local, "activities", added);
    local
}

/// Set in another worker's alert's number here, and in none of a worker's own,
/// a clock's milliseconds times a thousand (`alerts.rs`), until 2112.
const ELSEWHERE: u64 = 1 << 52;
/// The low bits of its own number that one keeps: twelve days of them.
const OWN_BITS: u32 = 40;

/// Another worker's alert `id` in this worker's listing, below 2^53 as apps
/// read ids as numbers: marked, its worker's range, and the end of its own
/// number. That is not all of it, so the worker's listing gives it back.
fn alert_id(worker: &str, id: u64) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in worker.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    ELSEWHERE | (hash % 0x1000) << OWN_BITS | (id & ((1 << OWN_BITS) - 1))
}

/// The full text of another worker's reply, as the coordinator marked its
/// reference: read on that worker. A reference of this worker's own is
/// read here.
fn final_text(link: &Arc<Link>, args: &Value) -> Result<Option<Value>> {
    let Some((worker, args)) =
        vendetta_coordinator::coordinator::route::WRAPPING.final_reference(args)
    else {
        return Ok(None);
    };
    send(link, on_worker(&worker, "read_final", args)).map(Some)
}

vendetta_instance::instance_local! {
    /// When the coordinator last said no other worker is linked: listings ask
    /// the fleet again only [`ALONE_FOR`] later, or at once when another worker's
    /// event comes. Each listing asked it, a round trip of hundreds of
    /// milliseconds through the coordinator, when this worker was the fleet.
    static ALONE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
}
const ALONE_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// The listings whose fleet answers are kept until another worker's event
/// says they changed, and the events that do.
const KEPT: &[(&str, &[Event])] = &[
    ("list_agents", &[Event::Agents]),
    ("list_history", &[Event::History]),
    (
        "overview",
        &[Event::Agents, Event::History, Event::Alerts, Event::Live],
    ),
    ("list_sandboxes", &[Event::Sandboxes, Event::Agents]),
    ("list_projects", &[Event::Projects]),
    ("project_files", &[Event::ProjectFiles]),
];
/// How long a kept answer serves at most: past an event lost on the way.
const KEPT_FOR: Duration = Duration::from_secs(10);
/// As long for the agents, whose changes come in order over the link that ends
/// when one is lost.
const AGENTS_KEPT_FOR: Duration = Duration::from_secs(60);
/// How many answers are kept, by method and arguments.
const KEPT_MAX: usize = 32;

/// The fleet's answers kept, and the generation of each method's: an event
/// that changes it starts a new one, and an answer asked before it is never
/// kept.
struct Kept {
    answers: std::collections::BTreeMap<String, (u64, std::time::Instant, Listed)>,
    generations: std::collections::BTreeMap<&'static str, u64>,
}

vendetta_instance::instance_local! {
    static KEPT_ANSWERS: Mutex<Kept> = Mutex::new(Kept {
        answers: std::collections::BTreeMap::new(),
        generations: std::collections::BTreeMap::new(),
    });
}

/// Another worker's `event`, or the link's change (`None`): the answers it
/// changes are asked again.
pub(crate) fn forget_kept(event: Option<&Event>) {
    let mut kept = KEPT_ANSWERS.lock().unwrap();
    for (method, events) in KEPT {
        if event.is_none_or(|event| events.contains(event)) {
            *kept.generations.entry(method).or_default() += 1;
            kept.answers
                .retain(|key, _| key.split('\0').next() != Some(*method));
        }
    }
}

/// The kept answer to `method` with `args`, or the generation an answer
/// asked now is kept under; `None` for a listing never kept.
fn kept(method: &str, args: &Value) -> Option<(String, Result<Listed, u64>)> {
    let (method, _) = KEPT.iter().find(|(kept, _)| *kept == method)?;
    let within = match *method {
        "list_agents" => AGENTS_KEPT_FOR,
        _ => KEPT_FOR,
    };
    let key = format!("{method}\0{args}");
    let kept = KEPT_ANSWERS.lock().unwrap();
    let generation = kept.generations.get(method).copied().unwrap_or_default();
    let answer = match kept.answers.get(&key) {
        Some((at, asked, answer)) if *at == generation && asked.elapsed() < within => {
            Ok(answer.clone())
        }
        _ => Err(generation),
    };
    Some((key, answer))
}

/// Keeps `answer`, asked at `generation`, unless the listing changed since
/// or a worker failed to answer.
fn keep(key: String, generation: u64, answer: &Listed) {
    if !answer.1.is_empty() {
        return;
    }
    let method = key.split('\0').next().unwrap_or_default();
    let mut kept = KEPT_ANSWERS.lock().unwrap();
    if kept.generations.get(method).copied().unwrap_or_default() != generation {
        return;
    }
    if kept.answers.len() >= KEPT_MAX {
        kept.answers.clear();
    }
    kept.answers
        .insert(key, (generation, std::time::Instant::now(), answer.clone()));
}

/// The other workers' answers to `method`, as the coordinator merged them:
/// `(id, name, result)`, a worker unreachable or slow left out. Without the
/// coordinator, none.
pub(crate) fn fleet(link: &Arc<Link>, method: &str, args: &Value) -> Vec<(String, String, Value)> {
    listed(link, method, args)
        .map(|(answered, _)| answered)
        .unwrap_or_default()
}

/// The fleet's answers to one listing: those that answered, and every other
/// enrolled worker, linked but failing or not linked at all.
pub(crate) struct Asked {
    pub answered: Vec<(String, String, Value)>,
    pub unanswered: Vec<Unanswered>,
}

/// An enrolled worker that gave no answer, and why, in the owner's words
/// (a place row shows its name beside it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unanswered {
    pub id: String,
    pub name: String,
    pub why: String,
    /// Linked, though its listing failed: a call to it may still go through.
    pub linked: bool,
}

/// Asks the fleet `method` as [`fleet`] does, keeping who did not answer:
/// a linked worker whose call failed, and each enrolled worker the
/// coordinator last named (`registry::fleet_places`) that is not linked.
pub(crate) fn asked(link: &Arc<Link>, method: &str, args: &Value) -> Asked {
    let (answered, mut unanswered) = match listed(link, method, args) {
        Ok(listed) => listed,
        Err(error) => {
            let unanswered = enrolled()
                .into_iter()
                .map(|(id, name)| Unanswered {
                    why: format!("The coordinator did not answer: {error:#}"),
                    id,
                    name,
                    linked: false,
                })
                .collect();
            return Asked {
                answered: Vec::new(),
                unanswered,
            };
        }
    };
    for (id, name) in enrolled() {
        let heard = answered.iter().any(|(answered, ..)| *answered == id)
            || unanswered.iter().any(|worker| worker.id == id);
        if !heard {
            unanswered.push(Unanswered {
                why: "Not linked to the coordinator now".into(),
                id,
                name,
                linked: false,
            });
        }
    }
    Asked {
        answered,
        unanswered,
    }
}

/// Each answering worker's `(id, name, result)`, and those whose call failed.
pub(super) type Listed = (Vec<(String, String, Value)>, Vec<Unanswered>);

/// The coordinator's `fleet_list`: each linked worker's answer, and those
/// whose call failed. None while the coordinator last said this worker is
/// alone.
pub(super) fn listed(link: &Arc<Link>, method: &str, args: &Value) -> Result<Listed> {
    if ALONE
        .lock()
        .unwrap()
        .is_some_and(|since| since.elapsed() < ALONE_FOR)
    {
        return Ok(Default::default());
    }
    use crate::control::load;
    // Asked again only after another worker's event says it changed.
    let kept = kept(method, args);
    let generation = match kept {
        Some((_, Ok(answer))) => {
            load::count(load::Count::Kept(load::method(method)));
            return Ok(answer);
        }
        Some((ref key, Err(generation))) => Some((key.clone(), generation)),
        None => None,
    };
    load::count(load::Count::Asked(load::method(method)));
    let listed = ask_fleet(link, method, args)?;
    if let Some((key, generation)) = generation {
        keep(key, generation, &listed);
    }
    Ok(listed)
}

/// The coordinator's `fleet_list`, asked.
fn ask_fleet(link: &Arc<Link>, method: &str, args: &Value) -> Result<Listed> {
    let answer = ask(
        link,
        "fleet_list",
        json!({"method": method, "params": args}),
        LISTING_TIME,
    )
    .inspect_err(|error| eprintln!("Coordinator: {method} of the fleet: {error:#}"))?;
    let workers = answer["workers"].as_array().cloned().unwrap_or_default();
    *ALONE.lock().unwrap() = workers.is_empty().then(std::time::Instant::now);
    let (mut answered, mut failed) = (Vec::new(), Vec::new());
    for worker in workers {
        let Some(id) = worker["id"].as_str().map(str::to_owned) else {
            continue;
        };
        let name = text(&worker, "name").to_owned();
        match worker["error"].as_str() {
            Some(error) => {
                eprintln!("Coordinator: {method} of {name}: {error}");
                failed.push(Unanswered {
                    why: format!("Did not answer: {error}"),
                    id,
                    name,
                    linked: true,
                });
            }
            None => answered.push((id, name, worker["result"].clone())),
        }
    }
    Ok((answered, failed))
}

/// Every other enrolled worker, `(id, name)`, as the coordinator last named
/// their places: none while this worker is alone.
pub(crate) fn enrolled() -> Vec<(String, String)> {
    let mut workers: Vec<(String, String)> = vendetta_projects::projects::registry::fleet_places()
        .into_iter()
        .filter(|place| !place.worker.is_empty() && !place.place.contains('/'))
        .map(|place| (place.worker, place.place))
        .collect();
    workers.sort();
    workers.dedup_by(|a, b| a.0 == b.0);
    workers
}

/// What every other worker's agents run, as each lists them.
pub(crate) struct OthersRunning {
    /// By worker, each conversation with its process, in that worker's own keys.
    listed: std::collections::HashMap<String, Vec<(String, String)>>,
    silent: Vec<String>,
}

impl OthersRunning {
    /// What `worker` runs; `None` while it is enrolled and does not answer. One
    /// that left the fleet runs nothing here.
    pub(crate) fn of(&self, worker: &str) -> Option<&[(String, String)]> {
        (!self.silent.iter().any(|silent| silent == worker))
            .then(|| self.listed.get(worker).map_or(&[][..], Vec::as_slice))
    }
}

/// The conversations `listing`'s agents run, each with its process.
pub(crate) fn running(listing: &Value) -> Vec<(String, String)> {
    let key = |agent: &Value, name: &str| agent[name].as_str().map(str::to_owned);
    listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|agent| Some((key(agent, "conversation_key")?, key(agent, "process_key")?)))
        .collect()
}

pub(crate) fn others_running() -> OthersRunning {
    let Asked {
        answered,
        unanswered,
    } = match link() {
        Some(link) => asked(&link, "list_agents", &json!({})),
        None => Asked {
            answered: Vec::new(),
            unanswered: unlinked(),
        },
    };
    OthersRunning {
        listed: answered
            .into_iter()
            .map(|(id, _, listing)| {
                let own = unwrapped(running(&listing));
                (id, own)
            })
            .collect(),
        silent: unanswered.into_iter().map(|worker| worker.id).collect(),
    }
}

/// What a worker runs, as it names it itself: the coordinator hands its
/// listing on with each key wrapped as that worker's.
fn unwrapped(running: Vec<(String, String)>) -> Vec<(String, String)> {
    let own = |key: String| match worker_identity(&key) {
        Some((_, inner)) => inner.to_owned(),
        None => key,
    };
    running
        .into_iter()
        .map(|(conversation, process)| (own(conversation), own(process)))
        .collect()
}

/// Every enrolled worker as unanswered, for a worker whose link to the
/// coordinator is down.
pub(crate) fn unlinked() -> Vec<Unanswered> {
    enrolled()
        .into_iter()
        .map(|(id, name)| Unanswered {
            why: "This host cannot reach the coordinator now".into(),
            id,
            name,
            linked: false,
        })
        .collect()
}

/// An entry of another worker's, marked as its, with this connection's handle.
fn adopt(control: &mut Control, id: &str, name: &str, mut entry: Value, history: bool) -> Value {
    let field = if history {
        "conversation_key"
    } else {
        "process_key"
    };
    theirs(&mut entry, id, name);
    managed(&mut entry);
    let key = text(&entry, field).to_owned();
    if entry.get("id").is_some() {
        entry["id"] = if worker_identity(&key).is_some() {
            json!(control.fleet_handle(Target { key, history }))
        } else {
            Value::Null
        };
    }
    entry
}

/// Adds the managers this worker's own copy of the teams gives `entry`,
/// another worker's: its listing names only those on that worker, since the
/// coordinator passes no worker's word on another's agents.
fn managed(entry: &mut Value) {
    let keys = vendetta_agents::agents::joining::keys(
        text(entry, "conversation_key"),
        text(entry, "process_key"),
    );
    let teams = vendetta_agents::agents::teams::current();
    let mut managers = teams.managers_of_any(&keys);
    if managers.is_empty() {
        return;
    }
    let named = entry["managers"].as_array().cloned().unwrap_or_default();
    managers.extend(named.iter().filter_map(Value::as_str));
    let mut seen = HashSet::new();
    managers.retain(|manager| seen.insert(*manager));
    entry["managers"] = json!(managers);
}

/// Another worker's entry as this worker lists it: nothing in it reads as
/// this worker's own process or pane (docs/protocol.md, "Routing"). The
/// other worker's `pid`, `pane`, `window`, and tmux session move to `worker`
/// with its id and name, the top-level fields zeroed as a sandbox's and a
/// person's are, and a sandbox's attach pane on that worker is none here.
/// Its `picture` goes: that file is the other worker's, and this one draws
/// its own, the same bytes, which its apps fetch from it.
fn theirs(entry: &mut Value, id: &str, name: &str) {
    let Some(map) = entry.as_object_mut() else {
        return;
    };
    // A history entry has no window, and names its session `tmux_session`.
    let theirs = |fields: &[&str], none: Value| {
        fields
            .iter()
            .find_map(|field| map.get(*field).filter(|value| !value.is_null()).cloned())
            .unwrap_or(none)
    };
    let worker = json!({"id": id, "name": name, "pid": theirs(&["pid"], json!(0)),
        "pane": theirs(&["pane"], json!("")), "window": theirs(&["window"], json!("")),
        "session": theirs(&["tmux_session_id", "tmux_session"], json!(""))});
    for field in ["pid", "pane_index", "window_index"] {
        if map.contains_key(field) {
            map.insert(field.into(), json!(0));
        }
    }
    for field in [
        "pane",
        "window",
        "window_name",
        "tmux_session_id",
        "tmux_session",
    ] {
        if map.contains_key(field) {
            map.insert(field.into(), json!(""));
        }
    }
    if map.contains_key("sessions") {
        map.insert("sessions".into(), json!([]));
    }
    if let Some(sandbox) = map.get_mut("sandbox").and_then(Value::as_object_mut) {
        sandbox.insert("host_pane".into(), Value::Null);
    }
    map.remove("picture");
    // The coordinator says which worker runs the Master, never its own listing.
    if vendetta_base::enrollment::told_master().is_none_or(|master| master.id != id) {
        map.remove("master");
    }
    map.insert("worker".into(), worker);
}

/// Other workers' conversations `list_history`'s `args` name by key.
fn named_elsewhere(args: &Value) -> Vec<String> {
    ["conversation_key", "conversation_keys"]
        .iter()
        .flat_map(|field| match &args[*field] {
            Value::String(key) => vec![key.clone()],
            Value::Array(keys) => keys
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        })
        .filter(|key| worker_identity(key).is_some())
        .collect()
}

/// Why worker `name` gave no history: what the coordinator says of it, by its name.
fn unheard(name: &str, error: anyhow::Error) -> anyhow::Error {
    if format!("{error:#}").starts_with("worker_unreachable: ") {
        return error;
    }
    let name = if name.is_empty() { "its worker" } else { name };
    error.context(format!(
        "worker_unreachable: {name} did not give its history"
    ))
}

/// `list_history` of conversations named by key: this worker's own, then
/// each other worker's asked of that worker by its keys, in one call per
/// worker, which finds one of any age while its transcript is kept, where the
/// fleet's listings hold only each worker's newest journals of the week. A
/// worker that cannot be asked fails the call: its conversation is unknown,
/// never gone. For one the owner removed, and for a run that ended, the
/// coordinator answers: none.
fn named_history(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut listing = control.call_inner("list_history", args.clone())?;
    let names: HashMap<String, String> = enrolled().into_iter().collect();
    let mut by_worker: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for key in named_elsewhere(args) {
        let (id, _) = worker_identity(&key).context("Not a worker's key")?;
        by_worker.entry(id.to_owned()).or_default().push(key);
    }
    let mut added = Vec::new();
    for (id, keys) in by_worker {
        let name = names.get(&id).cloned().unwrap_or_default();
        for keys in keys.chunks(256) {
            // Sent as that worker's own keys; the first routes the call.
            let inner: Vec<&str> = keys
                .iter()
                .filter_map(|key| worker_identity(key).map(|(_, inner)| inner))
                .collect();
            let asked = json!({"conversation_keys": inner});
            let answer = send(link, on_agent(&keys[0], "list_history", asked))
                .map_err(|error| unheard(&name, error))?;
            for field in ["recorded", "deleted"] {
                add_named(&mut listing, field, answer[field].clone());
            }
            if answer["incomplete"] == true {
                listing["incomplete"] = json!(true);
            }
            for entry in answer["entries"].as_array().cloned().unwrap_or_default() {
                if keys
                    .iter()
                    .any(|key| entry["conversation_key"] == key.as_str())
                {
                    added.push(adopt(control, &id, &name, entry, true));
                }
            }
        }
    }
    extend(&mut listing, "entries", added);
    sort_history(&mut listing);
    Ok(listing)
}

/// Has the pictures of conversations that are gone forgotten: each place's
/// are asked of it by key. It waits on every place that is slow to answer.
pub(crate) fn sweep_pictures(
    control: &mut Control,
    sweep: vendetta_agents::agents::pictures::Sweep,
) {
    let mut live: Option<Live> = None;
    sweep.run(|keys| {
        let live = live.get_or_insert_with(|| live_agents(control));
        held(control, live, keys)
    });
}

/// Which conversations the place that has `keys`, all of one place, holds,
/// live or recorded at any age; `None` when that is not certain.
pub(crate) fn held(control: &mut Control, live: &Live, keys: &[String]) -> Option<HashSet<String>> {
    let worker = worker_identity(keys.first()?).map(|(id, _)| id);
    let args = json!({"conversation_keys": keys});
    let listing = match (worker, link()) {
        (None, _) => control.call_inner("list_history", args),
        // One removed from the fleet has none: the coordinator says so.
        (Some(_), Some(link)) => named_history(control, &link, &args),
        (Some(_), None) if vendetta_projects::projects::registry::coordinated() => return None,
        // This worker left it.
        (Some(_), None) => return Some(HashSet::new()),
    }
    .ok()?;
    if listing["incomplete"] == true {
        return None;
    }
    let running = match worker {
        None => live.here.as_ref()?.clone(),
        Some(id) => match live.elsewhere.as_ref()?.get(id) {
            Some(running) => running.as_ref()?.clone(),
            // Answered for, yet not listed: it left the fleet, unless it was
            // linked only since.
            None if others_agents()?.contains_key(id) => return None,
            None => HashSet::new(),
        },
    };
    Some(
        conversations_in(&listing["entries"])
            .chain(conversations_in(&listing["recorded"]))
            .chain(running)
            .collect(),
    )
}

/// The live conversations everywhere.
pub(crate) struct Live {
    /// This worker's with its sandboxes'; `None` when they could not be listed.
    here: Option<HashSet<String>>,
    elsewhere: Option<OthersAgents>,
}

/// Each linked worker's live conversations by its id, `None` for one that
/// could not list them.
type OthersAgents = HashMap<String, Option<HashSet<String>>>;

/// The live conversations everywhere: one that just started may be in no
/// history yet.
pub(crate) fn live_agents(control: &mut Control) -> Live {
    let here = control
        .call_inner("list_agents", json!({}))
        .ok()
        .map(|listing| conversations_in(&listing["agents"]).collect());
    Live {
        here,
        elsewhere: others_agents(),
    }
}

/// The other workers' live conversations; `None` when the coordinator did
/// not answer.
fn others_agents() -> Option<OthersAgents> {
    let (answered, failed) = listed(&link()?, "list_agents", &json!({})).ok()?;
    let failed = failed.into_iter().map(|worker| (worker.id, None));
    Some(
        answered
            .into_iter()
            .map(|(id, _, listing)| (id, Some(conversations_in(&listing["agents"]).collect())))
            .chain(failed)
            .collect(),
    )
}

/// The keys of the conversations a listing's `entries` are of.
fn conversations_in(entries: &Value) -> impl Iterator<Item = String> + '_ {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["conversation_key"].as_str().map(str::to_owned))
}

fn listing(
    control: &mut Control,
    link: &Arc<Link>,
    method: &str,
    args: &Value,
    list: &str,
    history: bool,
) -> Result<Value> {
    let mut listing = control.call_inner(method, args.clone())?;
    let added = adopted(control, link, method, args, list, history);
    extend(&mut listing, list, added);
    if history {
        sort_history(&mut listing);
    }
    Ok(listing)
}

/// The other workers' entries of `method`'s `list`, as this worker lists
/// them.
fn adopted(
    control: &mut Control,
    link: &Arc<Link>,
    method: &str,
    args: &Value,
    list: &str,
    history: bool,
) -> Vec<Value> {
    let answered = fleet(link, method, args);
    adopt_all(control, answered, list, history)
}

fn adopt_all(
    control: &mut Control,
    answered: Vec<(String, String, Value)>,
    list: &str,
    history: bool,
) -> Vec<Value> {
    let mut added = Vec::new();
    for (id, name, result) in answered {
        for entry in result[list].as_array().cloned().unwrap_or_default() {
            added.push(adopt(control, &id, &name, entry, history));
        }
    }
    added
}

/// `list_history` of this worker's own keys, asked of every worker: one left
/// out may still be there, so `incomplete`, when an enrolled worker did not
/// answer or could not read all it has.
fn plain_history(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut listing = control.call_inner("list_history", args.clone())?;
    let Asked {
        answered,
        unanswered,
    } = asked(link, "list_history", args);
    if !unanswered.is_empty()
        || answered
            .iter()
            .any(|(.., result)| result["incomplete"] == true)
    {
        listing["incomplete"] = json!(true);
    }
    let added = adopt_all(control, answered, "entries", true);
    extend(&mut listing, "entries", added);
    sort_history(&mut listing);
    Ok(listing)
}

/// The other workers' entries of a listing alone, as [`listing`] adds them
/// to this worker's: none while this worker is not linked.
pub(crate) fn others(
    control: &mut Control,
    method: &str,
    args: &Value,
    list: &str,
    history: bool,
) -> Vec<Value> {
    let Some(link) = link() else {
        return Vec::new();
    };
    let mut entries = adopted(control, &link, method, args, list, history);
    // Pictures this worker draws, as `Control::call` marks the routed listing.
    vendetta_agents::agents::pictures::mark(&mut entries);
    entries
}

/// The other workers' live and recorded conversations, and whether that is
/// all of them: false while an enrolled worker or the coordinator does not
/// answer in the time left ([`vendetta_protocol_rt::deadline`]).
pub(crate) fn conversations(control: &mut Control) -> (Vec<Value>, bool) {
    let Some(link) = link() else {
        return (
            Vec::new(),
            !vendetta_projects::projects::registry::coordinated(),
        );
    };
    let mut whole = true;
    let mut entries = Vec::new();
    for (method, args, list, history) in [
        ("list_agents", json!({}), "agents", false),
        ("list_history", json!({"limit": 2000}), "entries", true),
    ] {
        // Unlike [`asked`]: a coordinator that says nothing leaves it unsure
        // though it has named no other worker here yet.
        let Ok((answered, unanswered)) = listed(&link, method, &args) else {
            return (entries, false);
        };
        whole &= unanswered.is_empty()
            && enrolled()
                .iter()
                .all(|(id, _)| answered.iter().any(|(answered, ..)| answered == id));
        for (id, name, result) in answered {
            for entry in result[list].as_array().cloned().unwrap_or_default() {
                entries.push(adopt(control, &id, &name, entry, history));
            }
        }
    }
    (entries, whole)
}

/// What another worker's `method` reads of the agent or entry `args` names
/// by its handle here.
pub(crate) fn read_by(control: &mut Control, method: &str, args: &Value) -> Result<Value> {
    let link = link().context("The coordinator is not linked")?;
    by_id(control, &link, method, args, false)?.context("No other worker's agent has that id")
}

/// This worker's sandboxes, then each other linked worker's, marked with it.
fn sandboxes(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    use vendetta_protocol::rpc::people as wire;
    let mut listing: wire::SandboxList =
        serde_json::from_value(control.call_inner("list_sandboxes", args.clone())?)?;
    for (id, name, result) in fleet(link, "list_sandboxes", args) {
        let Ok(theirs) = serde_json::from_value::<wire::SandboxList>(result) else {
            continue;
        };
        listing.sandboxes.extend(
            theirs
                .sandboxes
                .into_iter()
                .map(|sandbox| wire::SandboxEntry {
                    worker: Some(wire::SandboxWorker {
                        id: id.clone(),
                        name: name.clone(),
                    }),
                    ..sandbox
                }),
        );
    }
    Ok(serde_json::to_value(listing)?)
}

fn overview(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut board = control.call_inner("overview", args.clone())?;
    // Both asked at once, in the time of one: a caller waits for a listing no longer.
    let by = std::time::Instant::now() + deadline::within(LISTING_TIME);
    let (boards, listings) = std::thread::scope(|scope| {
        let listings = vendetta_instance::scoped(scope, || {
            deadline::by(by, || fleet(link, "project_files", &json!({})))
        });
        let boards = deadline::by(by, || fleet(link, "overview", args));
        (boards, listings.join().unwrap_or_default())
    });
    for (id, name, result) in boards {
        for section in SECTIONS {
            let added: Vec<Value> = result[section]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|entry| adopt(control, &id, &name, entry, false))
                .collect();
            extend(&mut board, section, added);
        }
    }
    let files = vendetta_projects::projects::file::waiting(files_elsewhere(listings));
    let files = files.into_iter().map(serde_json::to_value);
    extend(
        &mut board,
        "project_files",
        files.collect::<Result<_, _>>()?,
    );
    sort_overview(&mut board);
    Ok(board)
}

/// The schedules an agent may read other workers' runs of, and from when, in
/// Unix milliseconds: those listed here that do not prompt the Master, each
/// from the minute after the one it was made in. Nothing tells whose an unlisted
/// one's runs were, nor one's from before it was made.
fn open_schedules() -> Result<HashMap<String, i64>> {
    let records = vendetta_scheduler::records()?.into_iter();
    Ok(records
        .filter(|record| !record.schedule.master)
        .map(|record| {
            let from = record.created_minute.saturating_add(1);
            (record.schedule.id, from.saturating_mul(60_000))
        })
        .collect())
}

/// Schedules' past runs, each kept by the worker that ran it, oldest first, and
/// the workers whose runs are missing.
fn past_runs(control: &mut Control, link: Option<&Arc<Link>>, args: &Value) -> Result<Value> {
    let mut listing = control.call_inner("schedule_history", args.clone())?;
    let open = match control.is_owner()? {
        true => None,
        false => Some(open_schedules()?),
    };
    let asked = match link {
        Some(link) => asked(link, "schedule_history", args),
        None => Asked {
            answered: Vec::new(),
            unanswered: unlinked(),
        },
    };
    for (_, _, mut result) in asked.answered {
        clean(&mut result);
        let mut runs = result["history"].as_array().cloned().unwrap_or_default();
        if let Some(open) = &open {
            runs.retain(|run| {
                let from = open.get(text(run, "id"));
                from.is_some_and(|from| run["started_ms"].as_i64() >= Some(*from))
            });
        }
        extend(&mut listing, "history", runs);
    }
    let silent = asked.unanswered.into_iter().map(|worker| SilentWorker {
        id: worker.id,
        name: plain(&worker.name),
        why: plain(&worker.why),
        asked: worker.linked,
    });
    let silent: Vec<SilentWorker> = silent.collect();
    if !silent.is_empty() {
        listing["unanswered"] = serde_json::to_value(silent)?;
    }
    if let Some(runs) = listing["history"].as_array_mut() {
        runs.sort_by_key(|run| run["started_ms"].as_i64());
    }
    Ok(listing)
}

/// Projects: each other worker's places join the record they share,
/// `WORKER` for its own and `WORKER/PLACE` for its sandboxes'; a project only
/// another worker has is listed with its places alone.
fn projects(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut listing = control.call_inner("list_projects", args.clone())?;
    let asked = asked(link, "list_projects", args);
    // A worker that answered but lacks a project (its copy of the records
    // behind) is still a place of it, as one linked.
    let mut missing: Vec<Unanswered> = asked
        .answered
        .iter()
        .map(|(id, name, _)| Unanswered {
            id: id.clone(),
            name: name.clone(),
            why: String::new(),
            linked: true,
        })
        .collect();
    missing.extend(asked.unanswered);
    for (id, name, result) in asked.answered {
        // A place as that worker names it, as this one does.
        let theirs = |own: &str| {
            if own == vendetta_protocol::rpc::projects::HOST {
                name.clone()
            } else {
                format!("{name}/{own}")
            }
        };
        for run in objects(&result, "runs") {
            let listed = listing["runs"].as_array();
            if !listed.is_some_and(|runs| runs.iter().any(|known| known["kind"] == run["kind"])) {
                extend(&mut listing, "runs", vec![run]);
            }
        }
        for mut project in objects(&result, "projects") {
            let places: Vec<Value> = objects(&project, "places")
                .into_iter()
                .map(|mut place| {
                    let own = text(&place, "place").to_owned();
                    // Its sandboxes, and the runs it makes, are on it; its own host is a host.
                    if own == vendetta_protocol::rpc::projects::HOST {
                        place["kind"] = json!("host");
                    } else if place["kind"] == "run" {
                        place["on"] = json!(name);
                    } else {
                        place["kind"] = json!("sandbox");
                        place["on"] = json!(name);
                    }
                    place["place"] = json!(theirs(&own));
                    place["worker"] = json!(id);
                    place
                })
                .collect();
            let record = text(&project, "id").to_owned();
            let known = listing["projects"]
                .as_array_mut()
                .and_then(|projects| projects.iter_mut().find(|p| text(p, "id") == record));
            match known {
                Some(known) => extend(known, "places", places),
                None => {
                    // A project only that worker has, before the coordinator's records
                    // bring it here: its default place and checkouts named as this
                    // worker names them, so a launch by it goes there.
                    project["places"] = json!(places);
                    project["default_place"] = json!(theirs(text(&project, "default_place")));
                    project["checkouts"] = json!(objects(&project, "checkouts"));
                    for checkout in project["checkouts"].as_array_mut().into_iter().flatten() {
                        checkout["place"] = json!(theirs(text(checkout, "place")));
                        checkout["worker"] = json!(id);
                    }
                    extend(&mut listing, "projects", vec![project]);
                }
            }
        }
    }
    missing_places(
        &mut listing,
        &missing,
        &vendetta_projects::projects::registry::fleet_places(),
    );
    let workers = crate::worker::coordinator::workers().workers.into_iter();
    let runs: Vec<String> = workers
        .filter_map(|worker| worker.run.map(|_| worker.id))
        .collect();
    leave_out_runs(&mut listing, &runs);
    Ok(listing)
}

/// A run is of one project: `runs`, workers by id, are places of those they
/// have a checkout of alone.
fn leave_out_runs(listing: &mut Value, runs: &[String]) {
    for project in listing["projects"].as_array_mut().into_iter().flatten() {
        if let Some(places) = project["places"].as_array_mut() {
            places.retain(|place| {
                place["checkout"].is_string()
                    || !runs.iter().any(|run| run == text(place, "worker"))
            });
        }
    }
}

/// Each enrolled worker given, as a place of every project that lacks it,
/// with its system and tags as the coordinator last said and its checkout
/// there when the record knows one. One linked (its listing failed, or
/// lacked the project) is offered as its own would be: a launch there asks
/// it directly, and it refuses what it cannot start. One not linked is
/// refused `worker_unreachable` with why.
fn missing_places(
    listing: &mut Value,
    unanswered: &[Unanswered],
    known: &[vendetta_protocol::rpc::coordinator::WorkerPlace],
) {
    use vendetta_protocol::rpc::projects::refusals::WORKER_UNREACHABLE;
    for project in listing["projects"].as_array_mut().into_iter().flatten() {
        let mut added = Vec::new();
        for worker in unanswered {
            let listed = project["places"].as_array().is_some_and(|places| {
                places
                    .iter()
                    .any(|place| text(place, "place") == worker.name)
            });
            if listed {
                continue;
            }
            let place = known
                .iter()
                .find(|place| place.worker == worker.id && place.place == worker.name);
            let checkout = project["checkouts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|checkout| {
                    text(checkout, "worker") == worker.id
                        && text(checkout, "place") == worker.name
                        && checkout["state"]
                            .as_str()
                            .is_none_or(|state| state == "present")
                })
                .filter_map(|checkout| checkout["path"].as_str())
                .min_by_key(|path| path.len());
            let chats = project["chats"] == true;
            let mut choice = json!({
                "place": worker.name,
                "kind": "host",
                "worker": worker.id,
                "os": place.map(|place| place.os.as_str()).unwrap_or_default(),
                "tags": place.map(|place| place.tags.clone()).unwrap_or_default(),
                // Only a repository with a remote clones elsewhere.
                "clonable": worker.linked && !chats && checkout.is_none()
                    && (text(project, "id").starts_with("git:") || project["origin"].is_string()),
            });
            if !worker.linked {
                choice["reason"] = json!(format!("{WORKER_UNREACHABLE}: {}", worker.why));
            }
            if let Some(path) = checkout {
                choice["checkout"] = json!(path);
            }
            added.push(choice);
        }
        extend(project, "places", added);
    }
}

/// What a launch takes, with every place it can name: this worker's own
/// (`host` and its sandboxes), then each other linked worker and its sandboxes.
fn options(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut options: vendetta_protocol::rpc::agents::LaunchChoices =
        serde_json::from_value(control.call_inner("launch_options", args.clone())?)?;
    let mut places = vec![vendetta_protocol::rpc::projects::HOST.to_owned()];
    let own = control
        .call_inner("list_sandboxes", json!({}))
        .unwrap_or_default();
    places.extend(sandbox_names(&own));
    for (_, name, result) in fleet(link, "list_sandboxes", &json!({})) {
        let sandboxes: Vec<String> = sandbox_names(&result)
            .into_iter()
            .map(|sandbox| format!("{name}/{sandbox}"))
            .collect();
        places.push(name);
        places.extend(sandboxes);
    }
    crate::control::methods::agents::placement(&mut options, &places);
    places.extend(
        vendetta_people::hosts::runs::kinds()
            .into_iter()
            .map(|kind| kind.kind),
    );
    options.places = places;
    Ok(serde_json::to_value(options)?)
}

fn sandbox_names(listing: &Value) -> Vec<String> {
    listing["sandboxes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|sandbox| sandbox["name"].as_str())
        .filter(|name| *name != vendetta_protocol::rpc::projects::HOST)
        .map(str::to_owned)
        .collect()
}

/// A launch at another worker's place, `WORKER` or `WORKER/PLACE`: named,
/// or the default place of the project it names. That worker places it in
/// its checkout there, or clones one first.
fn create(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Option<Value>> {
    let place = match args["place"].as_str() {
        Some(place) => place.to_owned(),
        None => {
            let Some(id) = args["project_id"].as_str().filter(|id| !id.is_empty()) else {
                return Ok(None);
            };
            let known = vendetta_projects::projects::registry::records()?
                .into_iter()
                .find(|record| record.id == id)
                .map(|record| record.default_place);
            match known {
                Some(place) => place,
                // Not in this worker's records yet: the fleet's listing names
                // the worker that has it, before anything is looked up here.
                None => {
                    let listed = projects(control, link, &json!({}))?;
                    let Some(place) = listed["projects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|project| text(project, "id") == id)
                        .map(|project| text(project, "default_place").to_owned())
                    else {
                        return Ok(None);
                    };
                    place
                }
            }
        }
    };
    // A run is a worker of its own, which the coordinator's app names through
    // the one that made it: `WORKER/RUN`.
    let place = match vendetta_projects::places::split(&place) {
        (maker, run) if up(link, maker, run) => run.to_owned(),
        _ => place,
    };
    // Another worker's place goes there; this worker's own, and its
    // sandboxes', stay here (`coordinator/places.rs`).
    let workers = vendetta_projects::places::worker_names(
        vendetta_projects::projects::registry::fleet_places()
            .iter()
            .map(|place| place.place.as_str()),
    );
    // This worker's own name, or `NAME/SANDBOX`: its host or that sandbox,
    // as it names them itself.
    let me = vendetta_projects::projects::registry::me();
    if let (head, there) = vendetta_projects::places::split(&place)
        && !me.is_empty()
        && head == me
    {
        let mut own = args.clone();
        own["place"] = json!(there);
        return control.call_inner("create_agent", own).map(Some);
    }
    let (worker, rest) = match vendetta_projects::places::parse(&place, |name| {
        workers.contains(name)
    }) {
        vendetta_projects::places::Place::Worker { worker, place } => (worker, place),
        vendetta_projects::places::Place::Own(own)
            if own == vendetta_protocol::rpc::projects::HOST
                || vendetta_people::people::sandboxes::link::links()
                    .is_some_and(|links| links.get(own).is_some()) =>
        {
            return Ok(None);
        }
        vendetta_projects::places::Place::Own(own) if vendetta_people::hosts::runs::makes(own)? => {
            return Ok(None);
        }
        vendetta_projects::places::Place::Own(other) => vendetta_projects::places::split(other),
    };
    // The owner's, or a manager's for its team: the agent joins it, muted,
    // as one the manager starts on its own worker does.
    let caller = control.creator()?;
    let manager = control.create_manager(args)?;
    if control.team_creator()?.is_none() {
        // Else the owner's, or the worker's own (a project file's declared agent).
        control.require_owner_or_worker("create_agent")?;
    }
    let mut forwarded = args.clone();
    // A manager's agent runs with its team's model and effort, as one it
    // starts here does: decided here, where the team is, and named there.
    if let Some(manager) = &manager {
        let provider =
            vendetta_agents::agents::harnesses::launchable(forwarded["provider"].as_str())?
                .to_string();
        let chosen = vendetta_agents::agents::harnesses::Choice {
            model: forwarded["model"].as_str().map(str::to_owned),
            effort: forwarded["effort"].as_str().map(str::to_owned),
        };
        let teams = vendetta_agents::agents::teams::current();
        let choice = vendetta_agents::agents::harnesses::team_choice(
            &provider,
            chosen,
            teams.choice(manager, &provider),
            forwarded["project"].as_str().filter(|p| !p.is_empty()),
        );
        forwarded["provider"] = json!(provider);
        forwarded["model"] = json!(choice.model);
        forwarded["effort"] = json!(choice.effort);
    }
    forwarded["place"] = json!(rest);
    // That worker puts it in the team as it starts it, so no listing there
    // shows it without its manager: the coordinator holds the one copy.
    if let Some(manager) = &manager {
        let me = vendetta_base::enrollment::worker_id()
            .context("This worker has no id with the coordinator yet")?;
        forwarded["managed_by"] = json!(vendetta_agents::agents::shared::up(&me, manager));
    }
    let call = signed(control, None, on_worker(worker, "create_agent", forwarded))?;
    let mut result = send(link, call).map_err(|error| {
        match vendetta_protocol::rpc::launch::refuses_chat(&format!("{error:#}")) {
            true => anyhow::anyhow!(vendetta_protocol::rpc::launch::runs_older(&format!(
                "computer {worker}"
            ))),
            false => error,
        }
    })?;
    // Its place as this worker names it; a run being made there is a worker's name already.
    if let Some(there) = result["place"].as_str()
        && (result["job"].is_null() || result["clone"].is_object())
    {
        result["place"] = json!(vendetta_projects::places::join(worker, there));
    }
    if let (Some(manager), Some(key)) = (&manager, result["process_key"].as_str())
        && result["team"] == true
    {
        // This worker's copy has it before the caller hears of it.
        let key = [key.to_owned()];
        let _ = vendetta_agents::agents::teams::update(|teams| teams.assign(manager, &key));
        let _ = vendetta_agents::agents::mutes::update(|mutes| {
            vendetta_agents::agents::mutes::set(mutes, &key, true)
        });
        control.tell_new_member(manager, &key[0], caller.as_deref());
    }
    Ok(Some(result))
}

/// Whether `run` is a run's worker, and `maker`, which made it, is done
/// with it: until then an agent for it waits for its job there.
fn up(link: &Arc<Link>, maker: &str, run: &str) -> bool {
    if run == vendetta_protocol::rpc::projects::HOST
        || vendetta_people::hosts::runs::making(run).is_some()
    {
        return false;
    }
    let listed = ask(link, "list_workers", json!({}), CALL_TIME).unwrap_or_default();
    let known = |worker: &Value| worker["name"] == run && !worker["run"].is_null();
    if !listed["workers"]
        .as_array()
        .is_some_and(|workers| workers.iter().any(known))
    {
        return false;
    }
    let me = vendetta_projects::projects::registry::me();
    let jobs = if maker == me {
        Value::Null
    } else {
        send(link, on_worker(maker, "jobs", json!({}))).unwrap_or_default()
    };
    !jobs["jobs"].as_array().into_iter().flatten().any(|job| {
        job["kind"] == "host_create" && job["state"] == "running" && job["target"] == run
    })
}

fn by_id(
    control: &mut Control,
    link: &Arc<Link>,
    name: &str,
    args: &Value,
    for_agent: bool,
) -> Result<Option<Value>> {
    let target = match args["id"].as_str() {
        Some(id) => match control.fleet_target(id) {
            Some(target) => target,
            None => return Ok(None),
        },
        None => match args["conversation_key"]
            .as_str()
            .filter(|key| worker_identity(key).is_some())
        {
            Some(key) => Target {
                key: key.to_owned(),
                history: true,
            },
            None => return Ok(None),
        },
    };
    let host_id = args["id"].clone();
    let call = FleetCall {
        history: target.history,
        ..on_agent(&target.key, name, args.clone())
    };
    let claimed = args.get("origin").cloned();
    let call = signed(control, claimed, call)?;
    let mut result = match for_agent {
        true => one_call::send_for_agent(link, call)?,
        false => send(link, call)?,
    };
    restore_id(&mut result, host_id);
    Ok(Some(result))
}

/// `args`' call where it is only the owner's of a declared agent, made for one
/// who is not. The worker that has the agent decides; one a project file placed
/// there is known as declared only to the worker that runs the file, this one
/// or another, so those are asked first.
fn undeclared(
    control: &mut Control,
    link: &Arc<Link>,
    name: &str,
    args: &Value,
) -> Result<Option<Value>> {
    use vendetta_agents::agents::{bindings, prompts};
    let first = name == "deliver_first";
    if one_call::words(name).is_some_and(|words| !prompts::quits(text(args, words)))
        || control.worker_caller()
        || control.is_owner()?
    {
        return match first {
            true => by_keys(control, link, name, args, &["agent"]),
            false => by_id(control, link, name, args, false),
        };
    }
    if first {
        return first_quit(control, link, args).map(Some);
    }
    let id = text(args, "id");
    if let Some(target) = control.fleet_target(id) {
        // A live agent's handle names its process, a file its conversation.
        let conversation = match target.history {
            true => None,
            false => control.known_agent(&target.key),
        };
        let conversation = conversation
            .as_ref()
            .map_or(target.key.as_str(), |agent| text(agent, "conversation_key"));
        if bindings::is_declared(conversation, &target.key) || placed_by_file(link, conversation) {
            use vendetta_protocol::rpc::{
                agents::Closed,
                conversation::{SendRefusal, Sent},
            };
            let why = bindings::OWNER_STOPS.to_owned();
            return Ok(Some(match name {
                "close_agent" => serde_json::to_value(Closed {
                    id: id.to_owned(),
                    rejected: true,
                    reason: Some(why),
                    ..Closed::default()
                })?,
                "send_image" | "send_message" => serde_json::to_value(Sent {
                    reason: Some(SendRefusal::Other(why)),
                    ..Sent::refused(id)
                })?,
                _ => bail!("{}", bindings::OWNER_RESUMES),
            }));
        }
    }
    by_id(control, link, name, args, true)
}

/// A `deliver_first` that quits its agent, for one who is not the owner, as
/// [`undeclared`]. Its key alone names the agent: a pane may hold another.
fn first_quit(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    use vendetta_agents::agents::bindings;
    use vendetta_protocol::rpc::launch::{Delivered, FirstOutcome};
    let key = text(args, "agent");
    let refused = |why: &str| {
        Ok(serde_json::to_value(Delivered {
            outcome: FirstOutcome::Refused,
            reason: Some(why.to_owned()),
            conversation_key: None,
            row: None,
        })?)
    };
    let Some(agent) = control.known_agent(key) else {
        return refused("No agent listed here has that key");
    };
    let conversation = text(&agent, "conversation_key");
    if bindings::is_declared(conversation, text(&agent, "process_key"))
        || placed_by_file(link, conversation)
    {
        return refused(bindings::OWNER_STOPS);
    }
    let mut args = args.clone();
    if let Some(args) = args.as_object_mut() {
        args.remove("pane");
        args.remove("server_key");
    }
    let call = signed(control, None, on_agent(key, "deliver_first", args))?;
    one_call::send_for_agent(link, call)
}

/// Whether a project file another linked worker runs keeps `conversation`.
fn placed_by_file(link: &Arc<Link>, conversation: &str) -> bool {
    files_elsewhere(fleet(link, "project_files", &json!({})))
        .iter()
        .flat_map(|file| &file.agents)
        .any(|agent| {
            agent.conversation_key.as_deref() == Some(conversation)
                && !matches!(agent.state, "superseded" | "untrusted")
        })
}

/// A call naming agents by key in the arguments `names`, on the worker that
/// runs them. One naming a list of agents is asked of each worker that runs
/// some, this one too, and the answers are one, or the error says what each
/// did; any other names one worker's.
fn by_keys(
    control: &mut Control,
    link: &Arc<Link>,
    name: &str,
    args: &Value,
    names: &[&str],
) -> Result<Option<Value>> {
    let on = |key: &str| worker_identity(key).map(|(worker, _)| worker.to_owned());
    let mut workers: BTreeMap<Option<String>, Vec<&str>> = BTreeMap::new();
    for key in keys_in(args, names) {
        workers.entry(on(key)).or_default().push(key);
    }
    if workers.keys().all(Option::is_none) {
        return Ok(None);
    }
    if workers.len() == 1 {
        let key = workers.values().next().and_then(|keys| keys.first());
        let key = key.context("A call names an agent")?;
        let call = signed(control, None, on_agent(key, name, args.clone()))?;
        return send(link, call).map(Some);
    }
    let [list] = names else {
        bail!("worker_unsupported: a call naming agents of two workers");
    };
    ensure!(
        args[*list].is_array(),
        "worker_unsupported: a call naming agents of two workers"
    );
    let mut sides = Sides::default();
    let known = super::coordinator::workers().workers;
    let me = vendetta_projects::projects::registry::me();
    for (worker, keys) in &workers {
        let on = match worker {
            None if me.is_empty() => "this worker",
            None => &me,
            Some(id) => known
                .iter()
                .find(|known| known.id == *id)
                .map_or("another worker", |known| known.name.as_str()),
        };
        let mut part = args.clone();
        part[*list] = json!(keys);
        let answer = match worker {
            None => control.call_inner(name, part),
            Some(_) => send(link, on_agent(keys[0], name, part)),
        };
        sides.add(on, list, answer);
    }
    // Each part sets a state, so asking again for all of them is safe.
    sides.answer()
}

/// A call for the Master, on the worker that runs it (`MasterPlace::Elsewhere`):
/// `start_master`, or the command feed's `master_feed`. Without the
/// coordinator, refused: that worker cannot be reached.
pub fn master_call(method: &str, params: Value) -> Result<Value> {
    let link = link().ok_or_else(|| {
        anyhow::anyhow!(
            "master_unreachable: the Master runs on another worker, and this one has no link to the coordinator"
        )
    })?;
    let call = FleetCall {
        method: method.to_owned(),
        params,
        master: true,
        ..Default::default()
    };
    send(&link, call)
}

/// A call about another worker's agent named by its wrapped `key`, on that
/// worker, which runs it as its owner's: the caller's rights are this
/// worker's to check first. Without the coordinator, refused.
pub fn agent_call(key: &str, method: &str, params: Value) -> Result<Value> {
    let link = link().ok_or_else(|| {
        anyhow::anyhow!(
            "worker_unreachable: this agent runs on another worker, and this one has no link to the coordinator"
        )
    })?;
    send(&link, on_agent(key, method, params))
}

/// How long another worker has to tell its manager an update before it is asked
/// again, under the same request ID: the relay's other notices wait meanwhile.
const TELL_TIME: Duration = Duration::from_secs(5);

// Asked again for as long as an update is kept, that worker still knows its ID.
const _: () = assert!(
    vendetta_agents::agents::relay::KEEP.as_millis()
        < crate::control::requests::KEPT_MS.unsigned_abs() as u128
);

/// Asks `manager`'s worker once to tell it the team update `text`, under `id`.
pub fn tell_manager(manager: &str, text: &str, id: &str) -> vendetta_agents::agents::relay::Told {
    use vendetta_agents::agents::relay::Told;
    let Some(link) = link() else {
        // One that left its coordinator reaches no other worker's manager again.
        return match vendetta_base::enrollment::worker_id() {
            Some(_) => Told::Away {
                why: UNLINKED.into(),
                may_have_run: false,
            },
            None => Told::Refused(UNLINKED.into()),
        };
    };
    let params = json!({"manager": manager, "text": text, "update": true,
        "name": vendetta_protocol::prompt_lines::Own::TeamUpdate.name()});
    let call = FleetCall {
        request_id: Some(id.to_owned()),
        ..on_agent(manager, "team_update", params)
    };
    match one_call::send_once(&link, &call, TELL_TIME) {
        Ok(answer) => match answer["refused"].as_str() {
            Some(why) => Told::Refused(why.to_owned()),
            None => Told::Taken,
        },
        Err(error) if one_call::settles(&error) => Told::Refused(format!("{error:#}")),
        Err(error) => Told::Away {
            may_have_run: one_call::cut_off(&error) || one_call::still_runs(&error),
            why: format!("{error:#}"),
        },
    }
}

/// Another worker deleted one of its agents at this worker's call: the
/// fleet's kept listings name it still, and that worker's event saying so
/// may come after the answer, so they are asked again.
pub fn deleted_elsewhere() {
    forget_kept(None);
}

/// Conversations of this worker's deleted here: the coordinator has its app's
/// chats of them deleted (`fleet_chats_deleted`), told on a thread of its own,
/// so no deletion waits on the link. Another worker's or person's are theirs to
/// tell. Keys not yet told wait, across a restart too, for the next deletion or
/// link ([`retell_deleted`]).
pub fn tell_deleted(gone: &[DeletedConversation]) {
    // Without a coordinator there is none to tell.
    if vendetta_base::enrollment::worker_id().is_none() {
        return;
    }
    keep_untold(gone);
    retell_deleted();
}

fn keep_untold(gone: &[DeletedConversation]) {
    let own: Vec<DeletedConversation> = gone
        .iter()
        .filter(|deleted| {
            let key = &deleted.conversation;
            worker_identity(key).is_none() && vendetta_protocol::peer_identity(key).is_none()
        })
        .cloned()
        .collect();
    if own.is_empty() {
        return;
    }
    untold(|pending| {
        pending.extend(own);
        let over = pending.len().saturating_sub(UNTOLD_MAX);
        pending.drain(..over);
    });
}

/// Runs `change` on the keys not yet told, as saved, and saves what it changed.
fn untold<T>(change: impl FnOnce(&mut std::collections::VecDeque<DeletedConversation>) -> T) -> T {
    let path = vendetta_base::enrollment::directory().join("deleted-untold.json");
    let mut kept = UNTOLD.lock().unwrap_or_else(|p| p.into_inner());
    let pending = kept.get_or_insert_with(|| {
        vendetta_protocol_rt::load_json(&path, 16 * 1024 * 1024).unwrap_or_else(|error| {
            eprintln!("Fleet: deletions the coordinator has not heard of: {error:#}");
            Default::default()
        })
    });
    let before = pending.clone();
    let answer = change(pending);
    if *pending != before {
        let saved = serde_json::to_vec(pending)
            .map_err(anyhow::Error::from)
            .and_then(|raw| vendetta_protocol_rt::write_private(&path, &raw));
        if let Err(error) = saved {
            eprintln!("Fleet: keeping deletions the coordinator has not heard of: {error:#}");
        }
    }
    answer
}

/// Tells the coordinator of deletions it has not heard of yet, when linked:
/// as the link comes up, and after each deletion.
pub fn retell_deleted() {
    if untold(|pending| pending.is_empty()) {
        return;
    }
    let Some(link) = link() else {
        return;
    };
    if TELLING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        // The thread telling now takes what was added before it finishes.
        return;
    }
    let spawned = vendetta_instance::Builder::new()
        .name("fleet chats deleted".into())
        .spawn(move || {
            loop {
                let told = tell_untold(|deleted| {
                    ask(
                        &link,
                        "fleet_chats_deleted",
                        json!({"deleted": deleted}),
                        CALL_TIME,
                    )
                    .map(drop)
                });
                TELLING.store(false, std::sync::atomic::Ordering::Release);
                if let Err(error) = told {
                    eprintln!(
                        "Fleet: the coordinator's app's chats of a deletion here, told again at the next link: {error:#}"
                    );
                    return;
                }
                // A deletion that came while the last chunk was told, and saw
                // this thread telling, is told now.
                let more = !untold(|pending| pending.is_empty());
                if !more || TELLING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    return;
                }
            }
        });
    if spawned.is_err() {
        TELLING.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Sends the untold keys, oldest first, [`TELL_CHUNK`] at a time, each
/// chunk forgotten once told; the first failure keeps it and the rest.
fn tell_untold(mut send: impl FnMut(&[DeletedConversation]) -> Result<()>) -> Result<()> {
    loop {
        let chunk: Vec<DeletedConversation> =
            untold(|pending| pending.iter().take(TELL_CHUNK).cloned().collect());
        if chunk.is_empty() {
            return Ok(());
        }
        send(&chunk)?;
        // Forgets what was told, unless the oldest were dropped meanwhile.
        untold(|pending| {
            for key in &chunk {
                if pending.front() == Some(key) {
                    pending.pop_front();
                }
            }
        });
    }
}

vendetta_instance::instance_local! {
    /// This worker's deleted conversations the coordinator has not heard of,
    /// oldest first, once read from their file; at most [`UNTOLD_MAX`], the
    /// oldest dropped past it.
    static UNTOLD: Mutex<Option<std::collections::VecDeque<DeletedConversation>>> =
        Mutex::new(None);
}
vendetta_instance::instance_local! {
    /// A thread is telling the coordinator of them.
    static TELLING: AtomicBool = AtomicBool::new(false);
}
/// The most keys one `fleet_chats_deleted` names, as the coordinator takes.
const TELL_CHUNK: usize = 256;
/// The most untold keys kept while the coordinator does not answer.
const UNTOLD_MAX: usize = 8_192;

/// The coordinator's word on whether this worker holds `job` at `epoch`;
/// `None` while it is down.
pub fn lease_fence(job: &str, epoch: u64) -> Option<Result<()>> {
    let link = link()?;
    Some(
        ask(
            &link,
            "lease_fence",
            json!({"lease": {"job": job, "epoch": epoch}}),
            SCHEDULE_TIME,
        )
        .map(drop),
    )
}

/// A call on another worker's schedule there: `run_schedule`, by its target.
pub fn schedule_call(worker: &str, method: &str, params: Value) -> Result<Value> {
    let link = link().ok_or_else(|| {
        anyhow::anyhow!(
            "{}: this schedule runs on another worker, and this one has no link to the coordinator",
            vendetta_protocol::rpc::coordinator::COORDINATOR_UNREACHABLE
        )
    })?;
    send(&link, on_worker(worker, method, params))
}

/// The fleet's change, told to this worker's subscribers.
pub fn delivered(hooks: &Hooks, event: Event) {
    // Another worker is there: listings ask the fleet again.
    *ALONE.lock().unwrap() = None;
    forget_kept(Some(&event));
    // Another worker's projects changed, or the coordinator's: synced again.
    if event == Event::Projects {
        vendetta_projects::projects::registry::want_sync();
    }
    // The coordinator's workers changed: their list is asked again.
    if event == Event::Workers {
        super::coordinator::want_workers();
    }
    if passed_on(&event) {
        (hooks.deliver)(&event);
    }
}

/// A worker left the fleet for good: its timers, prompts, and cards are read
/// again, and are nobody's now. While it was only away they were kept.
pub fn left(hooks: &Hooks) {
    for event in [
        Event::Alerts,
        Event::Prompts,
        Event::Secrets {
            changed: vec![Changed::Requests],
        },
    ] {
        delivered(hooks, event);
    }
}

/// The link went down or came up: listings change either way.
pub fn changed(hooks: &Hooks) {
    forget_kept(None);
    for event in [
        Event::Agents,
        Event::History,
        Event::Sandboxes,
        Event::Projects,
        Event::ProjectFiles,
        Event::Notes,
        Event::Prompts,
        Event::Secrets {
            changed: vec![Changed::Requests],
        },
    ] {
        (hooks.deliver)(&event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_workers_alert_number_is_never_one_of_this_workers_own() {
        // Alerts set now, and as this century ends.
        let own = [1_798_189_819_152_000_u64, 4_102_444_800_000_000];
        for own in own {
            assert_eq!(own & ELSEWHERE, 0);
            let there = alert_id("8ce1217ea890d002", own);
            assert_ne!(there & ELSEWHERE, 0);
            assert!(there < 1 << 53, "apps read numbers exactly below 2^53");
            // Another's of one worker, or one of another worker, has another number.
            assert_ne!(there, alert_id("8ce1217ea890d002", own + 1));
            assert_ne!(there, alert_id("9810591106d197ad", own));
        }
    }

    #[test]
    fn a_fleet_answer_is_kept_until_another_workers_event_changes_it() {
        let args = json!({"limit": 5});
        let answer: Listed = (
            vec![("w".into(), "mac".into(), json!({"entries": []}))],
            Vec::new(),
        );
        let Some((key, Err(generation))) = kept("list_history", &args) else {
            panic!("nothing kept yet");
        };
        keep(key, generation, &answer);
        assert!(matches!(kept("list_history", &args), Some((_, Ok(_)))));
        // Another listing's change keeps it; its own asks again.
        forget_kept(Some(&Event::Agents));
        assert!(matches!(kept("list_history", &args), Some((_, Ok(_)))));
        forget_kept(Some(&Event::History));
        let Some((key, Err(newer))) = kept("list_history", &args) else {
            panic!("kept past its change");
        };
        // An answer asked before a change is never kept.
        keep(key.clone(), generation, &answer);
        assert!(matches!(kept("list_history", &args), Some((_, Err(_)))));
        // Nor one a worker failed to give.
        let failed: Listed = (Vec::new(), vec![worker("w", "mac", true)]);
        keep(key, newer, &failed);
        assert!(matches!(kept("list_history", &args), Some((_, Err(_)))));
        // A link's change forgets everything; calls by handle are never kept.
        forget_kept(None);
        assert!(kept("read_agent", &args).is_none());
    }
    #[test]
    fn a_declared_agents_place_is_named_as_this_worker_names_it() {
        let workers = ["b".to_owned(), "c".to_owned()];
        let at = |place| placed(place, "b", "a", &workers);
        assert_eq!(at("host"), "b");
        assert_eq!(at("shop"), "b/shop");
        assert_eq!(at("a"), "host");
        assert_eq!(at("a/shop"), "shop");
        assert_eq!(at("c"), "c");
        assert_eq!(at("c/shop"), "c/shop");
    }
    use vendetta_protocol::rpc::coordinator::WorkerPlace;

    fn worker(id: &str, name: &str, linked: bool) -> Unanswered {
        Unanswered {
            id: id.into(),
            name: name.into(),
            why: "Not linked to the coordinator now".into(),
            linked,
        }
    }

    #[test]
    fn deletions_are_told_in_chunks_and_what_failed_is_kept_for_the_next_link() {
        let deleted = |key: String| DeletedConversation {
            conversation: key,
            processes: vec!["p".into()],
        };
        let keys: Vec<DeletedConversation> =
            (0..600).map(|n| deleted(format!("claude:{n}"))).collect();
        let mut gone = keys.clone();
        let session = vendetta_protocol::conversation_key("boot", "claude", 1, "1", "s");
        let theirs = vendetta_protocol::worker_key("00112233aabbccdd", &session).unwrap();
        gone.push(deleted(theirs));
        // Of no coordinator: there is none to tell.
        tell_deleted(&gone);
        assert_eq!(untold(|pending| pending.len()), 0);
        // Unlinked: nothing is sent, and only this worker's own keys wait.
        keep_untold(&gone);
        assert_eq!(untold(|pending| pending.len()), 600);
        let mut sent = Vec::new();
        let failed = tell_untold(|chunk| {
            sent.push(chunk.to_vec());
            anyhow::ensure!(sent.len() < 2, "the coordinator is restarting");
            Ok(())
        });
        assert!(failed.is_err());
        assert_eq!(sent[0], keys[..256]);
        // The worker restarts before the next link.
        *UNTOLD.lock().unwrap() = None;
        assert_eq!(
            untold(|pending| pending.len()),
            344,
            "the failed chunk and the rest wait"
        );
        sent.clear();
        tell_untold(|chunk| {
            sent.push(chunk.to_vec());
            Ok(())
        })
        .unwrap();
        assert_eq!(sent.iter().map(Vec::len).collect::<Vec<_>>(), [256, 88]);
        assert_eq!(sent.concat(), keys[256..]);
        assert!(untold(|pending| pending.is_empty()));
        // Unanswered for long, the oldest are dropped past the cap.
        let many: Vec<DeletedConversation> = (0..UNTOLD_MAX + 5)
            .map(|n| deleted(format!("claude:{n}")))
            .collect();
        keep_untold(&many);
        let pending = untold(|pending| pending.clone());
        assert_eq!(pending.len(), UNTOLD_MAX);
        assert_eq!(pending.front(), Some(&deleted("claude:5".into())));
    }

    #[test]
    fn another_workers_entry_keeps_no_process_pane_or_picture_of_its() {
        let mut entry = json!({"conversation_key": "claude:a", "pid": 7, "pane": "%1",
            "window": "@2", "tmux_session_id": "$3", "picture": format!("gen-{}", "a".repeat(64))});
        theirs(&mut entry, "w2", "studio");
        assert_eq!(
            entry,
            json!({"conversation_key": "claude:a", "pid": 0, "pane": "", "window": "",
                "tmux_session_id": "", "worker": {"id": "w2", "name": "studio", "pid": 7,
                "pane": "%1", "window": "@2", "session": "$3"}})
        );
    }

    #[test]
    fn another_workers_history_entry_names_its_session_and_no_null() {
        let mut entry = json!({"conversation_key": "claude:a", "pid": 7, "pane": "%1",
            "tmux_session": "$3"});
        theirs(&mut entry, "w2", "studio");
        assert_eq!(
            entry,
            json!({"conversation_key": "claude:a", "pid": 0, "pane": "", "tmux_session": "",
                "worker": {"id": "w2", "name": "studio", "pid": 7, "pane": "%1", "window": "",
                "session": "$3"}})
        );
        // `vendetta agent find` decodes it as the protocol types it.
        serde_json::from_value::<vendetta_protocol::AgentWorker>(entry["worker"].clone()).unwrap();
    }

    #[test]
    fn a_worker_that_did_not_answer_is_still_a_place_of_every_project() {
        let mut listing = json!({"projects": [
            {"id": "git:example.dev/o/shop", "places": [{"place": "host"}], "checkouts": [
                {"worker": "w2", "place": "studio", "path": "/home/u/shop/wt", "state": "present"},
                {"worker": "w2", "place": "studio", "path": "/home/u/shop", "state": "present"}]},
            {"id": "local:host:ab", "places": [{"place": "host"}], "checkouts": []},
            {"id": "chats", "chats": true, "places": [{"place": "host"}], "checkouts": []},
            {"id": "git:example.dev/o/app", "places": [{"place": "host"}, {"place": "mac"}], "checkouts": []},
        ]});
        let known = [
            WorkerPlace {
                place: "mac".into(),
                worker: "w1".into(),
                os: "macos".into(),
                tags: vec!["m4".into()],
            },
            WorkerPlace {
                place: "mac/box".into(),
                worker: "w1".into(),
                os: "linux".into(),
                tags: Vec::new(),
            },
        ];
        missing_places(
            &mut listing,
            &[worker("w1", "mac", true), worker("w2", "studio", false)],
            &known,
        );
        let places = |index: usize| listing["projects"][index]["places"].clone();
        // Linked though its listing failed: a clone there, as its own would say.
        assert_eq!(
            places(0)[1],
            json!({"place": "mac", "kind": "host", "worker": "w1", "os": "macos", "tags": ["m4"], "clonable": true})
        );
        // Not linked: refused, its main checkout named.
        assert_eq!(
            places(0)[2],
            json!({"place": "studio", "kind": "host", "worker": "w2", "os": "", "tags": [], "clonable": false,
                   "checkout": "/home/u/shop",
                   "reason": "worker_unreachable: Not linked to the coordinator now"})
        );
        // A repository with no remote never clones elsewhere; Chats never clones.
        assert_eq!(places(1)[1]["clonable"], false);
        assert_eq!(places(2)[1]["clonable"], false);
        assert!(places(2)[1].get("reason").is_none());
        // A worker already listed is not listed again.
        assert_eq!(
            places(3)
                .as_array()
                .unwrap()
                .iter()
                .filter(|place| place["place"] == "mac")
                .count(),
            1
        );
    }
}
