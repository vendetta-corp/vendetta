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
use vendetta_base::link::{Link, SCHEDULE_TIME, ask, link, settled};
pub(crate) use vendetta_coordinator::coordinator::joins::Unanswered;
use vendetta_coordinator::coordinator::{joins, route::HARNESS_LIMITS};
use vendetta_people::people::remote::{
    SECTIONS, Sides, add_named, extend, keys_in, restore_id, sort_history, sort_overview, text,
};
use vendetta_protocol::project_file::FileStatus;
use vendetta_protocol::reach::{Asker, NAMES, Reach, reach};
use vendetta_protocol::rpc::coordinator::{
    FleetCall, HARNESSES_PROTOCOL, PickPlace, PickedPlace, WorkerState,
};
use vendetta_protocol::rpc::deletions::{DeletedConversation, DeletionAsked, DeletionTakenBack};
use vendetta_protocol::rpc::harnesses::HarnessList;
use vendetta_protocol::rpc::launch::{asks_the_next, none_starts};
use vendetta_protocol::rpc::people::JobKind;
use vendetta_protocol::rpc::plugins::{ListPrompts, Prompts};
use vendetta_protocol::rpc::projects::{AUTO, refusals::HARNESS_NOT_READY};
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
        Asker::Anyone => Ok(()),
        Asker::OwnerOrWorker => control.require_owner_or_worker(name),
        Asker::Owner => control.require_owner(name),
    }
}

/// What this worker's own app is told of another worker's agent: unknown here, never gone.
pub(crate) const OWN_ALONE: &str = "worker_unreachable: this app shows its own computer's agents; connect it to the coordinator for the others";

/// One call by this worker's own app, which is answered with this worker's
/// own alone, its sandboxes and people included, and starts agents only here.
/// `None` for this worker to answer as it is.
pub fn own_alone(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    use vendetta_projects::projects::registry;
    use vendetta_protocol::rpc::projects::HOST;
    let named = match reach(name) {
        Some(Reach::At) => {
            let at = text(args, "at");
            !at.is_empty() && at != registry::me()
        }
        Some(Reach::Given(_)) => giver(args).is_some(),
        _ => names_elsewhere(control, args) || !named_elsewhere(args).is_empty(),
    };
    ensure!(!named, OWN_ALONE);
    match name {
        "list_projects" => own_projects(control, args).map(Some),
        "start_master" => {
            use vendetta_base::enrollment::{MasterPlace, master_place};
            ensure!(
                !matches!(master_place(), MasterPlace::Elsewhere(_)),
                OWN_ALONE
            );
            Ok(None)
        }
        "create_agent" | "create_schedule" | "update_schedule" if registry::coordinated() => {
            let place = text(args, "place");
            ensure!(place.is_empty() || !leaves(place), OWN_ALONE);
            let id = text(args, "project_id");
            if !place.is_empty() || id.is_empty() {
                return Ok(None);
            }
            // Its project's default place, unless that is another worker's. Named, as
            // the coordinator has a schedule without one run where the Master does.
            let default = registry::records()?
                .into_iter()
                .find(|record| record.id == id)
                .map(|record| record.default_place)
                .filter(|place| !leaves(place));
            let mut args = args.clone();
            args["place"] = json!(default.as_deref().unwrap_or(HOST));
            control.call_inner(name, args).map(Some)
        }
        _ => Ok(None),
    }
}

/// Whether an agent started at `place` runs on another worker, or on a host made for it.
fn leaves(place: &str) -> bool {
    let on = place.split('/').next().unwrap_or_default();
    vendetta_projects::projects::registry::fleet_places()
        .iter()
        .any(|known| known.place == place || known.place == on)
        || vendetta_people::hosts::runs::kinds()
            .iter()
            .any(|kind| kind.kind == on)
}

/// `list_projects` for this worker's own app: the projects this worker has,
/// with its own places and checkouts. One with no checkout anywhere stays.
fn own_projects(control: &mut Control, args: &Value) -> Result<Value> {
    use vendetta_protocol::rpc::projects::{HOST, PlaceKind, Projects};
    let mut listing: Projects =
        serde_json::from_value(control.call_inner("list_projects", args.clone())?)?;
    listing.runs.clear();
    let closed = closed().is_some_and(|(_, own)| own);
    listing.projects.retain_mut(|project| {
        let record = &mut project.record;
        let nowhere = record.checkouts.is_empty();
        record
            .checkouts
            .retain(|checkout| checkout.worker.is_empty());
        project
            .places
            .retain(|place| place.kind != PlaceKind::Run && !closed);
        if leaves(&record.default_place) {
            record.default_place = HOST.into();
        }
        record.chats || nowhere || project.agents > 0 || !record.checkouts.is_empty()
    });
    Ok(serde_json::to_value(listing)?)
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
            joins::missing_places(
                &mut listing,
                &unlinked(),
                &vendetta_projects::projects::registry::fleet_places(),
            );
            leave_out_closed(&mut listing);
            offer_auto(&mut listing, &runs());
            return Ok(Some(listing));
        }
        if name == "harnesses"
            && args["fleet"] == true
            && vendetta_projects::projects::registry::coordinated()
        {
            return harnesses(control, None, args).map(Some);
        }
        if name == "schedule_history" && vendetta_projects::projects::registry::coordinated() {
            return past_runs(control, None, args).map(Some);
        }
        // Another worker's conversation is unknown here, never gone, while
        // this host is of the fleet.
        let elsewhere = match reach(name) {
            Some(Reach::Agent(..) | Reach::Here(_) | Reach::Kept) => names_elsewhere(control, args),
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
        "harness_limits" => limits(control, &link, args).map(Some),
        "project_files" => {
            let mut listing = control.call_inner(name, args.clone())?;
            let added = files_elsewhere(fleet(&link, name, &json!({}))).into_iter();
            let added = added.map(serde_json::to_value).collect::<Result<_, _>>()?;
            extend(&mut listing, "files", added);
            Ok(Some(listing))
        }
        "list_projects" => {
            let asked = asked(&link, name, args);
            projects(control, args, asked).map(Some)
        }
        "schedule_history" => past_runs(control, Some(&link), args).map(Some),
        "create_agent" => create(control, &link, args),
        "read_final" => final_text(&link, args),
        "launch_options" => options(control, &link, args).map(Some),
        "harnesses" if args["fleet"] == true => harnesses(control, Some(&link), args).map(Some),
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
                if names.contains(&"id") {
                    by_id(control, &link, name, args)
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
            Some(Reach::Kept) if names_elsewhere(control, args) => {
                control.require_supervised(name)?;
                control.require_owner_decision(name)?;
                by_keys(control, &link, name, args, &["conversation_key"])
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
    if name == "jobs"
        && may_ask(control, name, Asker::Owner).is_err()
        && let Some(jobs) = answer.get_mut("jobs").and_then(Value::as_array_mut)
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
            let asked = asked_to_act(&link, "project_files", &json!({}));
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
    joins::files(answered, me.as_deref(), &own_name, &names)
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
    if let Some(key) =
        (args.conversation_key.as_deref()).filter(|key| worker_identity(key).is_some())
    {
        let link = link().context(UNLINKED)?;
        let answer = send(
            &link,
            on_agent(key, "prompts", serde_json::to_value(&args)?),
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
    let Some(id) = args["id"].as_u64().filter(|id| id & joins::ELSEWHERE != 0) else {
        return Ok(None);
    };
    let refused = may_ask(control, "cancel_alert", Asker::OwnerOrWorker).err();
    let agent = match &refused {
        Some(_) => control.launcher()?,
        None => None,
    };
    let link = link().context(UNLINKED)?;
    let asked = asked_to_act(&link, "alerts", &json!({}));
    let found = asked.answered.iter().find_map(|(worker, _, listed)| {
        let mut alerts = listed["alerts"].as_array()?.iter();
        let number = |alert: &Value| alert["id"].as_u64();
        let alert = alerts
            .find(|alert| number(alert).is_some_and(|own| joins::alert_id(worker, own) == id))?;
        Some((worker, number(alert)?, alert["conversation_key"].as_str()))
    });
    // Whose it is, that worker alone says: an agent too hears that it can't now.
    if found.is_none() && (refused.is_none() || agent.is_some()) {
        let its = |worker: &str| joins::alert_id(worker, id) == id;
        if let Some(silent) = asked.unanswered.iter().find(|worker| its(&worker.id)) {
            bail!("worker_unreachable: {}: {}", silent.name, silent.why);
        }
        let answered = |id: &str| asked.answered.iter().any(|(worker, ..)| worker == id);
        let known = super::coordinator::workers().workers;
        let away = |worker: &&vendetta_protocol::rpc::coordinator::Worker| {
            its(&worker.id) && !answered(&worker.id)
        };
        if let Some(away) = known.iter().find(away) {
            bail!(
                "worker_unreachable: {}: Not linked to the coordinator now",
                away.name
            );
        }
    }
    if let Some(refused) = refused {
        let its = found
            .and_then(|(.., key)| key)
            .map(|key| own_key(key).unwrap_or(key));
        ensure!(agent.is_some() && its == agent.as_deref(), refused);
    }
    let (worker, own, _) = found.with_context(|| format!("No alert {id} is waiting"))?;
    let mut cancelled = send(&link, on_worker(worker, "cancel_alert", json!({"id": own})))?;
    cancelled["id"] = json!(id);
    Ok(Some(cancelled))
}

/// This worker's alerts with every other linked worker's: theirs keyed to
/// their agents' wrapped conversations, each id made this listing's own so
/// none meets another worker's. Without the coordinator, this worker's alone.
pub fn alerts(mut local: Value) -> Value {
    let Some(link) = link() else {
        return local;
    };
    let mut added = Vec::new();
    for (id, _, result) in fleet(&link, "alerts", &json!({})) {
        for mut entry in joins::numbered(&id, "alerts", &result, false) {
            // Set there for an agent of this worker's.
            if let Some(own) = entry["conversation_key"].as_str().and_then(own_key) {
                entry["conversation_key"] = json!(own);
            }
            added.push(entry);
        }
    }
    extend(&mut local, "alerts", added);
    local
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

/// This worker's Live Activities with every other linked worker's: an
/// agent's named by its wrapped conversation, any other's by its worker too.
pub fn live(mut local: Value) -> Value {
    let Some(link) = link() else {
        return local;
    };
    let mut added = Vec::new();
    for (id, _, result) in fleet(&link, "live", &json!({})) {
        added.extend(joins::activities(&id, &result, false));
    }
    extend(&mut local, "activities", added);
    local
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
    static ALONE: Mutex<Alone> = Mutex::new(Alone { since: None, heard: 0 });
}

/// Whether this worker is the whole fleet, as last said.
struct Alone {
    since: Option<std::time::Instant>,
    /// Counts other workers' events: an answer asked for before one is no word on now.
    heard: u64,
}

impl Alone {
    fn now(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() < ALONE_FOR)
    }

    /// Another worker is there.
    fn hear(&mut self) {
        self.since = None;
        self.heard += 1;
    }

    /// The coordinator named no other worker, or did, asked when `heard` was as given.
    fn told(&mut self, alone: bool, heard: u64) {
        self.since = (alone && self.heard == heard).then(std::time::Instant::now);
    }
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
    ("launch_options", &[Event::Workers]),
    ("plugin_offers", &[Event::Services, Event::Workers]),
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
        let matches_ui = *method == "plugin_offers" && matches!(event, Some(Event::Ui { .. }));
        if event.is_none_or(|event| events.contains(event)) || matches_ui {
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

/// Asks the fleet `method` as [`fleet`] does, keeping who did not answer:
/// a linked worker whose call failed, and each enrolled worker the
/// coordinator last named (`registry::fleet_places`) that is not linked.
pub(crate) fn asked(link: &Arc<Link>, method: &str, args: &Value) -> Asked {
    with_silent(listed(link, method, args))
}

/// [`asked`] for an action that decides by the answer ([`listed_to_act`]).
fn asked_to_act(link: &Arc<Link>, method: &str, args: &Value) -> Asked {
    with_silent(listed_to_act(link, method, args))
}

fn with_silent(listed: Result<Listed>) -> Asked {
    let (answered, mut unanswered) = match listed {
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
    if ALONE.lock().unwrap().now() {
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
    let listed = ask_fleet(link, method, args, Duration::ZERO)?;
    if let Some((key, generation)) = generation {
        keep(key, generation, &listed);
    }
    Ok(listed)
}

/// [`listed`] for an action that decides by the answer: the coordinator waits
/// for a list that is on its way, as right after its worker linked. What only
/// shows a list never does.
fn listed_to_act(link: &Arc<Link>, method: &str, args: &Value) -> Result<Listed> {
    // One kept since before a worker linked lacks that worker.
    let me = vendetta_base::enrollment::worker_id();
    let known = super::coordinator::workers().workers.into_iter();
    let known = known.map(|worker| worker.id);
    let mut others = known.filter(|id| Some(id) != me.as_ref());
    let generation = match kept(method, args) {
        Some((_, Ok(kept)))
            if others.all(|id| kept.0.iter().any(|(answered, ..)| *answered == id)) =>
        {
            return Ok(kept);
        }
        Some((key, Err(generation))) => Some((key, generation)),
        Some((key, Ok(_))) => {
            let generation = KEPT_ANSWERS
                .lock()
                .unwrap()
                .generations
                .get(method)
                .copied()
                .unwrap_or_default();
            Some((key, generation))
        }
        None => None,
    };
    // Answered before the time of the work this is part of is over.
    let most = deadline::within(LISTING_TIME).saturating_sub(Duration::from_secs(1));
    let listed = ask_fleet(link, method, args, most)?;
    if let Some((key, generation)) = generation {
        keep(key, generation, &listed);
    }
    Ok(listed)
}

/// The coordinator's `fleet_list`, asked: it may wait for `most`, if at all,
/// for the lists on their way.
fn ask_fleet(link: &Arc<Link>, method: &str, args: &Value, most: Duration) -> Result<Listed> {
    let mut asked = json!({"method": method, "params": args});
    if !most.is_zero() {
        asked["wait_ms"] = json!(most.as_millis() as u64);
    }
    let heard = ALONE.lock().unwrap().heard;
    let answer = ask(link, "fleet_list", asked, LISTING_TIME)
        .inspect_err(|error| eprintln!("Coordinator: {method} of the fleet: {error:#}"))?;
    let workers = answer["workers"].as_array().cloned().unwrap_or_default();
    // Not every worker has a part in these, so an empty answer is no word on the others.
    if ![HARNESS_LIMITS, "harnesses"].contains(&method) {
        ALONE.lock().unwrap().told(workers.is_empty(), heard);
    }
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
        Some(link) => asked_to_act(&link, "list_agents", &json!({})),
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

/// Conversation keys of agents working (`teams::works`) on the workers named in
/// `needed`, read only from the listing of other computers this worker already
/// holds (`KEPT_ANSWERS`), with no network call. Returns `None` if no fresh
/// listing is held or any worker in `needed` is missing from it (fail safe:
/// treat as working).
pub(crate) fn working_elsewhere_cached(
    needed: &std::collections::HashSet<String>,
) -> Option<std::collections::HashSet<String>> {
    if needed.is_empty() {
        return Some(std::collections::HashSet::new());
    }
    let (_, Ok(listed)) = kept("list_agents", &json!({}))? else {
        return None;
    };
    working_from_asked(needed, with_silent(Ok(listed)))
}

/// Conversation keys of agents working (`teams::works`) on the linked workers
/// named in `needed`, wrapped as `worker:<id>:...`, asking the fleet live if
/// needed. Returns `None` if any worker in `needed` could not be reached
/// (fail safe: treat as working).
pub(crate) fn working_elsewhere(
    needed: &std::collections::HashSet<String>,
) -> Option<std::collections::HashSet<String>> {
    if needed.is_empty() {
        return Some(std::collections::HashSet::new());
    }
    let link = link()?;
    working_from_asked(needed, asked_to_act(&link, "list_agents", &json!({})))
}

fn working_from_asked(
    needed: &std::collections::HashSet<String>,
    Asked {
        answered,
        unanswered,
    }: Asked,
) -> Option<std::collections::HashSet<String>> {
    if unanswered.iter().any(|worker| needed.contains(&worker.id)) {
        return None;
    }
    for id in needed {
        if !answered.iter().any(|(answered, ..)| answered == id) {
            return None;
        }
    }
    let mut working = std::collections::HashSet::new();
    for (id, _, listing) in answered {
        if !needed.contains(&id) {
            continue;
        }
        for agent in listing["agents"].as_array().into_iter().flatten() {
            if !vendetta_agents::agents::teams::works(agent) {
                continue;
            }
            for field in ["conversation_key", "process_key"] {
                let Some(key) = agent[field].as_str().filter(|k| !k.is_empty()) else {
                    continue;
                };
                if worker_identity(key).is_some() {
                    working.insert(key.to_owned());
                } else if let Some(wrapped) = vendetta_protocol::worker_key(&id, key) {
                    working.insert(wrapped);
                }
            }
        }
    }
    Some(working)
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
    // The coordinator says which worker runs the Master, never its own listing.
    let master = vendetta_base::enrollment::told_master().is_some_and(|master| master.id == id);
    joins::entry(&mut entry, id, name, master);
    joins::managed(&mut entry, &vendetta_agents::agents::teams::current());
    vendetta_agents::agents::waiting_deletions::mark([&mut entry]);
    // One that a chat had here is this worker's own.
    let own = vendetta_base::enrollment::worker_id();
    for early in entry
        .get_mut("early_keys")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some((worker, key)) = early.as_str().and_then(worker_identity)
            && own.as_deref() == Some(worker)
        {
            *early = json!(key);
        }
    }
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

/// Why worker `name` gave no history: what the coordinator says of it, by its name. One that
/// just started says so itself, and is asked again.
fn unheard(name: &str, error: anyhow::Error) -> anyhow::Error {
    let said = format!("{error:#}");
    if ["worker_unreachable: ", "worker_starting: "]
        .iter()
        .any(|code| said.starts_with(code))
    {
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
                let early = |key: &String| {
                    let mut early = entry["early_keys"].as_array().into_iter().flatten();
                    early.any(|early| early == key.as_str())
                };
                if !(keys.iter()).any(|key| entry["conversation_key"] == key.as_str() || early(key))
                {
                    continue;
                }
                // A chat that moved is of the computer that has it now.
                let of = worker_identity(text(&entry, "conversation_key"));
                let (id, name) = match of.filter(|(of, _)| *of != id) {
                    Some((of, _)) => (of.to_owned(), names.get(of).cloned().unwrap_or_default()),
                    None => (id.clone(), name.clone()),
                };
                added.push(adopt(control, &id, &name, entry, true));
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
    let (answered, failed) = listed_to_act(&link()?, "list_agents", &json!({})).ok()?;
    let failed = failed.into_iter().map(|worker| (worker.id, None));
    Some(
        answered
            .into_iter()
            .map(|(id, _, listing)| (id, Some(conversations_in(&listing["agents"]).collect())))
            .chain(failed)
            .collect(),
    )
}

/// The keys of the conversations a listing's `entries` are of, with those they had before they moved.
fn conversations_in(entries: &Value) -> impl Iterator<Item = String> + '_ {
    let entries = entries.as_array().into_iter().flatten();
    entries
        .flat_map(|entry| {
            let early = entry["early_keys"].as_array().into_iter().flatten();
            std::iter::once(&entry["conversation_key"]).chain(early)
        })
        .filter_map(|key| key.as_str().map(str::to_owned))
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

/// `harness_limits` with the other workers' beside this one's: none of one that
/// is away, older, or without the harness. Only what the types hold goes on.
fn limits(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    use vendetta_protocol::rpc::control::{LimitsHere, WorkerLimits};
    let mut here: LimitsHere =
        serde_json::from_value(control.call_inner(HARNESS_LIMITS, args.clone())?)?;
    here.name = vendetta_projects::projects::registry::me();
    here.workers = fleet(link, HARNESS_LIMITS, args)
        .into_iter()
        .filter_map(|(id, name, result)| {
            let there: LimitsHere = serde_json::from_value(result).ok()?;
            let limits = there.limits?;
            Some(WorkerLimits {
                id,
                name,
                limits,
                email: there.email,
            })
        })
        .collect();
    Ok(serde_json::to_value(here)?)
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
        let Ok((answered, unanswered)) = listed_to_act(&link, method, &args) else {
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
    by_id(control, &link, method, args)?.context("No other worker's agent has that id")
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
        let worker = wire::SandboxWorker { id, name };
        listing.sandboxes.extend(
            theirs
                .sandboxes
                .into_iter()
                .map(|sandbox| wire::SandboxEntry {
                    worker: Some(worker.clone()),
                    ..sandbox
                }),
        );
        listing.answered.push(worker);
    }
    Ok(serde_json::to_value(listing)?)
}

fn overview(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut board = control.call_inner("overview", args.clone())?;
    // Both in one listing's time, though the coordinator hangs.
    let by = std::time::Instant::now() + deadline::within(LISTING_TIME);
    let (boards, listings) = deadline::by(by, || {
        let boards = fleet(link, "overview", args);
        (boards, fleet(link, "project_files", &json!({})))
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
fn projects(control: &mut Control, args: &Value, asked: Asked) -> Result<Value> {
    let mut listing = control.call_inner("list_projects", args.clone())?;
    let runs = runs();
    let known = vendetta_projects::projects::registry::fleet_places();
    joins::projects(
        &mut listing,
        asked.answered,
        asked.unanswered,
        &known,
        &runs,
    );
    leave_out_closed(&mut listing);
    offer_auto(&mut listing, &runs);
    Ok(listing)
}

/// The worker no agent may start on, by id, and whether it is this one.
fn closed() -> Option<(String, bool)> {
    let workers = crate::worker::coordinator::workers().workers;
    let closed = workers.into_iter().find(|worker| worker.no_agents)?.id;
    let own = vendetta_base::enrollment::enrolled_id().as_ref() == Some(&closed);
    Some((closed, own))
}

fn leave_out_closed(listing: &mut Value) {
    if let Some((closed, own)) = closed() {
        joins::leave_out_closed(listing, Some(&closed), own);
    }
}

/// The workers that are runs, by id.
fn runs() -> Vec<String> {
    let workers = crate::worker::coordinator::workers().workers.into_iter();
    workers
        .filter_map(|worker| worker.run.map(|_| worker.id))
        .collect()
}

/// Offers Auto in the whole `listing`; on a host another worker made, Auto is that host.
fn offer_auto(listing: &mut Value, runs: &[String]) {
    use vendetta_projects::projects::registry;
    if !registry::contained() {
        let apart: Vec<String> = runs.iter().cloned().chain(registry::made()).collect();
        joins::offer_auto(listing, &apart);
        // `create_auto` starts it here then.
        if link().is_none_or(|link| link.protocol() < HARNESSES_PROTOCOL) {
            for project in listing["projects"].as_array_mut().into_iter().flatten() {
                if project["auto"] == true {
                    project["auto_here"] = json!(true);
                }
            }
        }
    }
}

/// What a launch takes, with every place it can name: this worker's own
/// (`host` and its sandboxes), then each other linked worker and its sandboxes.
fn options(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut options: vendetta_protocol::rpc::agents::LaunchChoices =
        serde_json::from_value(control.call_inner("launch_options", args.clone())?)?;
    let mut places = Vec::new();
    if !closed().is_some_and(|(_, own)| own) {
        places.push(vendetta_protocol::rpc::projects::HOST.to_owned());
        let own = control
            .call_inner("list_sandboxes", json!({}))
            .unwrap_or_default();
        places.extend(sandbox_names(&own));
    }
    // A worker that just linked is a place before what it has was synced.
    let me = vendetta_base::enrollment::enrolled_id();
    let synced = vendetta_projects::projects::registry::fleet_places();
    for worker in super::coordinator::workers().workers {
        if worker.state != WorkerState::Linked
            || worker.no_agents
            || Some(&worker.id) == me.as_ref()
        {
            continue;
        }
        let theirs = synced.iter().filter(|place| place.worker == worker.id);
        let theirs = theirs.map(|place| place.place.clone());
        let sandboxes: Vec<String> = theirs.filter(|place| *place != worker.name).collect();
        places.push(worker.name);
        places.extend(sandboxes);
    }
    for (_, name, answer) in fleet(link, "launch_options", &json!({})) {
        if let Ok(theirs) =
            serde_json::from_value::<vendetta_protocol::rpc::agents::LaunchChoices>(answer)
        {
            let host = vendetta_protocol::rpc::projects::HOST;
            if let Some(headless) = theirs.headless.get(host).filter(|there| !there.is_empty()) {
                options.headless.insert(name.clone(), headless.clone());
            }
            if let Some(defaults) = theirs.defaults.get(host) {
                options.defaults.insert(name, defaults.clone());
            }
        }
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

/// A launch on `auto`: on the computer whose turn it is, as the coordinator
/// picks it, and the answer's `place` names it. One that refuses clearly, with
/// nothing started or saved there, passes it on to the next; an answer that was
/// lost never does, since the agent may run. `None` is this computer: for a
/// caller who may start none on another, a launch about this one's own files or
/// screen, and a coordinator that picks none.
fn create_auto(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Option<Value>> {
    let named = |field: &str| args[field].as_str().is_some_and(|value| !value.is_empty());
    let here = named("person")
        || args["placement"] == "terminal"
        || (!named("project_id") && (named("cwd") || named("project")));
    if here {
        return Ok(None);
    }
    if control.team_creator()?.is_none() && control.require_owner_or_worker("create_agent").is_err()
    {
        return Ok(None);
    }
    let me = match vendetta_projects::projects::registry::me() {
        me if !me.is_empty() => me,
        // Just joined, before the link's first sync finished: sync now so Auto
        // asks the coordinator instead of falling back to this computer alone.
        _ => {
            vendetta_projects::projects::registry::sync(&|method, params| {
                ask(link, method, params, CALL_TIME)
            })?;
            let me = vendetta_projects::projects::registry::me();
            if me.is_empty() {
                return Ok(None);
            }
            me
        }
    };
    let mut launch = args.clone();
    // Found here, for the pick and the launch alike: not each computer's own default.
    let harness = crate::control::methods::launch::harness_of(control, args)?;
    if args["session_profile"]["provider"].is_null() {
        launch["provider"] = json!(harness);
    }
    // A computer without the login its model runs on passes it on.
    if args["login"].is_null()
        && let Some(model) = args["model"].as_str()
        && let Some(login) = vendetta_agents::agents::harnesses::model_login(&harness, model)
    {
        launch["login"] = json!({"provider": login});
    }
    let mut asked = PickPlace {
        harness,
        project_id: args["project_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        refused: Vec::new(),
    };
    // Each computer that refused, and why.
    let mut refusals: Vec<(String, String)> = Vec::new();
    loop {
        let picked = ask(
            link,
            "fleet_pick_place",
            serde_json::to_value(&asked)?,
            CALL_TIME,
        );
        let picked: PickedPlace = match picked {
            Ok(picked) => serde_json::from_value(picked)?,
            // A made host's worker is told of no other, and an older coordinator picks none.
            Err(error) if refusals.is_empty() && picks_none(&format!("{error:#}")) => {
                return Ok(None);
            }
            Err(error) if refusals.is_empty() => return Err(error),
            Err(_) => bail!("{}", none_starts(&asked.harness, &refusals)),
        };
        ensure!(
            !asked.refused.contains(&picked.worker),
            "{HARNESS_NOT_READY}: the coordinator picked {} again",
            picked.worker
        );
        launch["place"] = json!(picked.place);
        match picked.checks {
            true => launch["picked"] = json!(true),
            false => {
                launch.as_object_mut().map(|fields| fields.remove("picked"));
            }
        }
        let refused = match create(control, link, &launch) {
            Ok(Some(mut answer)) => match answer["refused"].as_str() {
                Some(refused) if asks_the_next(refused) => refused.to_owned(),
                _ => {
                    let there = match answer["place"].as_str() {
                        // This worker's own answer names its place as it does itself.
                        Some(place) if picked.worker == me && !picked.place.contains('/') => {
                            vendetta_projects::places::join(&me, place)
                        }
                        _ => picked.place,
                    };
                    answer["place"] = json!(there);
                    return Ok(Some(answer));
                }
            },
            Ok(None) => bail!("{} is no computer of the coordinator's", picked.place),
            Err(error) => {
                let said = format!("{error:#}");
                if settled::cut_off(&error) || settled::still_runs(&error) || !asks_the_next(&said)
                {
                    return Err(error);
                }
                said
            }
        };
        refusals.push((picked.worker.clone(), refused));
        asked.refused.push(picked.worker);
    }
}

/// Whether the coordinator said that it picks no computer for this worker.
fn picks_none(error: &str) -> bool {
    error.contains("Unknown method")
        || error.starts_with(vendetta_protocol::rpc::hosts::PROVISIONED_HOST)
}

/// A launch at another worker's place, `WORKER` or `WORKER/PLACE`: named,
/// or the default place of the project it names. That worker places it in
/// its checkout there, or clones one first.
fn create(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Option<Value>> {
    let place = match args["place"].as_str() {
        Some(AUTO) => {
            vendetta_projects::projects::placing::auto_is_free()?;
            return create_auto(control, link, args);
        }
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
                    let asked = asked_to_act(link, "list_projects", &json!({}));
                    // One that is off has its projects in the records.
                    let made = vendetta_projects::projects::registry::made();
                    let silent = (asked.unanswered.iter())
                        .filter(|worker| worker.linked && !made.contains(&worker.name));
                    let silent: Vec<_> = silent.map(|worker| worker.name.clone()).collect();
                    let listed = projects(control, &json!({}), asked)?;
                    let Some(place) = listed["projects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|project| text(project, "id") == id)
                        .map(|project| text(project, "default_place").to_owned())
                    else {
                        ensure!(
                            silent.is_empty(),
                            "worker_unreachable: {} did not answer, and may have the project {id}",
                            silent.join(" and ")
                        );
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
    // There it would be any computer, not the sandbox of that name.
    if vendetta_projects::places::split(&place).1 == AUTO {
        vendetta_projects::projects::placing::taken("sandbox")?;
    }
    // Another worker's place goes there; this worker's own, and its
    // sandboxes', stay here (`coordinator/places.rs`).
    let workers = vendetta_projects::places::worker_names(
        vendetta_projects::projects::registry::fleet_places()
            .iter()
            .map(|place| place.place.as_str()),
    );
    let me = vendetta_projects::projects::registry::me();
    let (worker, rest) = match vendetta_projects::places::parse(&place, |name| {
        workers.contains(name) || (!me.is_empty() && name == me)
    }) {
        // This worker's own name, or `NAME/SANDBOX`: its host or that sandbox,
        // as it names them itself.
        vendetta_projects::places::Place::Worker { worker, place } if worker == me => {
            let mut own = args.clone();
            own["place"] = json!(place);
            return control.call_inner("create_agent", own).map(Some);
        }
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
    if args["chat"].is_string() && !control.goes_on_with_a_chat()? {
        // It may be in use there: that computer makes one.
        forwarded
            .as_object_mut()
            .map(|fields| fields.remove("chat"));
    }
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
        let project = forwarded["project"]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(str::to_owned);
        let choice = vendetta_agents::agents::harnesses::team_choice(
            &provider,
            &[chosen],
            teams.choice(manager, &provider),
            project.as_deref(),
        );
        forwarded["provider"] = json!(provider);
        forwarded["model"] = json!(choice.model);
        forwarded["effort"] = json!(choice.effort);
        // Send the role's or team's headless choice to another computer (never a
        // sandbox), only when the call named no placement and the harness can run
        // headless. With nothing chosen, omit placement so that computer's default counts.
        if forwarded.get("placement").is_none_or(Value::is_null)
            && forwarded.get("terminal").is_none_or(Value::is_null)
            && forwarded["manager"] != true
            && rest == vendetta_protocol::rpc::projects::HOST
            && vendetta_agents::agents::harness::capabilities(&provider).headless
        {
            let workflow_project = control
                .calling_agent()
                .and_then(|entry| entry["project"].as_str().map(str::to_owned))
                .or(project)
                .unwrap_or_default();
            let role_headless = forwarded["role"]
                .as_str()
                .map(str::trim)
                .and_then(|name| {
                    vendetta_projects::workflows::resolve::named_role(&workflow_project, name)
                })
                .and_then(|(_, role)| role.team.headless);
            let team_headless =
                vendetta_projects::workflows::resolve::team_settings(&workflow_project)
                    .headless
                    .map(|origin| origin.value);
            if let Some(headless) = role_headless.or(team_headless) {
                forwarded["placement"] = json!(if headless { "headless" } else { "tmux" });
            }
        }
    }
    forwarded["place"] = json!(rest);
    // That worker puts it in the team as it starts it, so no listing there
    // shows it without its manager: the coordinator holds the one copy.
    if let Some(manager) = &manager {
        let me = vendetta_base::enrollment::worker_id()
            .context("This worker has no id with the coordinator yet")?;
        forwarded["managed_by"] = json!(vendetta_agents::agents::shared::up(&me, manager));
    }
    // A new manager's members, wherever each runs, as the fleet names them.
    let members = forwarded.get_mut("members").and_then(Value::as_array_mut);
    if let Some(members) = members.filter(|members| !members.is_empty()) {
        let me = vendetta_base::enrollment::worker_id()
            .context("This worker has no id with the coordinator yet")?;
        for member in members {
            if let Some(key) = member.as_str() {
                *member = json!(vendetta_agents::agents::shared::up(&me, key));
            }
        }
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
    // Some questions, and the Master's restart, are the owner's alone, which the worker of the
    // agent knows.
    let others = matches!(name, "answer_agent_question" | "restart_agent")
        && control.require_owner_decision(name).is_err();
    let call = signed(control, claimed, call)?;
    let mut result = match others {
        true => one_call::send_for_agent(link, call)?,
        false => send(link, call)?,
    };
    restore_id(&mut result, host_id);
    Ok(Some(result))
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

/// [`agent_call`] about a chat, whether or not its agent runs.
pub fn chat_call(key: &str, method: &str, params: Value) -> Result<Value> {
    let call = FleetCall {
        history: true,
        ..on_agent(key, method, params)
    };
    send(&link().context(UNLINKED)?, call)
}

/// Leaves the owner's deletion of `key`, whose worker is off, with the
/// coordinator, which has that worker delete it once it is back.
pub fn delete_later(key: &str, exited: bool) -> Result<DeletionAsked> {
    let link = link().context(UNLINKED)?;
    let asked = json!({"agent": key, "exited": exited});
    let kept = ask(&link, "fleet_delete_later", asked, LISTING_TIME)?;
    Ok(serde_json::from_value(kept)?)
}

/// The owner takes the deletion of `key` back.
pub fn take_back_deletion(key: &str) -> Result<DeletionTakenBack> {
    use vendetta_protocol::rpc::coordinator::COORDINATOR_UNREACHABLE;
    let id = vendetta_base::enrollment::worker_id()
        .context("This host has joined no coordinator, so no deletion waits")?;
    let link = link().with_context(|| {
        format!("{COORDINATOR_UNREACHABLE}: take it back once the coordinator is reached again")
    })?;
    let back = json!({"agent": vendetta_agents::agents::shared::up(&id, key)});
    let answer = ask(&link, "fleet_take_back_deletion", back, LISTING_TIME)?;
    Ok(serde_json::from_value(answer)?)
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
        Err(error) if settled::settles(&error) => Told::Refused(format!("{error:#}")),
        Err(error) => Told::Away {
            may_have_run: settled::cut_off(&error) || settled::still_runs(&error),
            why: format!("{error:#}"),
        },
    }
}

vendetta_instance::instance_local! {
    /// Each other computer's harnesses as last told, by its worker.
    static HARNESSES: Mutex<std::collections::BTreeMap<String, HarnessList>> =
        Mutex::new(std::collections::BTreeMap::new());
}

/// The harnesses of all the owner's computers, this one's first. Those last told stay while
/// their computer, or the coordinator, can't be asked: chats of their agents are still there.
/// `partial` while a linked one never told its own.
fn harnesses(control: &mut Control, link: Option<&Arc<Link>>, args: &Value) -> Result<Value> {
    let own: HarnessList = serde_json::from_value(control.call_inner("harnesses", args.clone())?)?;
    let (told, silent) = link
        .and_then(|link| listed(link, "harnesses", &json!({})).ok())
        .unwrap_or_default();
    let mut others = HARNESSES.lock().unwrap();
    for (id, _, list) in told {
        if let Ok(list) = serde_json::from_value(list) {
            others.insert(id, list);
        }
    }
    let partial = silent.iter().any(|worker| !others.contains_key(&worker.id));
    let lists = std::iter::once(own).chain(others.values().cloned());
    let harnesses = HarnessList {
        partial,
        ..joins::harnesses(lists)
    };
    Ok(serde_json::to_value(harnesses)?)
}

/// Another worker deleted one of its agents at this worker's call: the
/// fleet's kept listings name it still, and that worker's event saying so
/// may come after the answer, so they are asked again.
pub fn deleted_elsewhere() {
    forget_kept(None);
}

/// Stateful service sessions pinned to the worker that started them.
pub(crate) fn sessions() -> &'static vendetta_base::link::offers::Sessions {
    vendetta_instance::instance_local! {
        static SESSIONS: std::sync::OnceLock<vendetta_base::link::offers::Sessions> =
            std::sync::OnceLock::new();
    }
    SESSIONS.get_or_init(Default::default)
}

vendetta_instance::instance_local! {
    static KEPT_OFFERS: Mutex<Option<(u64, std::time::Instant, Vec<vendetta_base::link::offers::WorkerOffers>)>> =
        Mutex::new(None);
}

/// All owner computers' plugin offers, ordered by the one fleet routing rule
/// (caller's own computer first, then coordinator host, Master, join order).
/// `None` when not coordinated, contained, unlinked, or speaking an older link protocol.
pub(crate) fn plugin_offers() -> Option<Vec<vendetta_base::link::offers::WorkerOffers>> {
    use vendetta_base::link::offers::{self, WorkerOffers};
    use vendetta_projects::projects::registry;
    if !registry::coordinated() || registry::contained() {
        return None;
    }
    let link = link()?;
    if link.protocol() < vendetta_protocol::rpc::coordinator::OFFERS_PROTOCOL {
        return None;
    }
    let mut workers = vec![WorkerOffers {
        id: String::new(),
        name: registry::me(),
        linked: true,
        caller: true,
        coordinator_host: false,
        master: false,
        enrolled_ms: 0,
        plugins: crate::control::server::local_plugin_offers().plugins,
    }];
    if ALONE.lock().unwrap().now() {
        return Some(workers);
    }
    let generation = KEPT_ANSWERS
        .lock()
        .unwrap()
        .generations
        .get("plugin_offers")
        .copied()
        .unwrap_or_default();
    let cached = KEPT_OFFERS
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(at, asked, _)| *at == generation && asked.elapsed() < KEPT_FOR)
        .map(|(_, _, remote)| remote.clone());
    let remote = match cached {
        Some(remote) => remote,
        None => {
            let mut remote = Vec::new();
            if let Ok(answer) = ask(
                &link,
                "fleet_list",
                json!({"method": "plugin_offers", "params": {}}),
                LISTING_TIME,
            ) {
                for entry in answer["workers"].as_array().into_iter().flatten() {
                    let Some(id) = entry["id"].as_str() else {
                        continue;
                    };
                    let plugins = serde_json::from_value::<
                        Vec<vendetta_protocol::rpc::plugins::PluginOffer>,
                    >(entry["result"]["plugins"].clone())
                    .unwrap_or_default();
                    remote.push(WorkerOffers {
                        id: id.to_owned(),
                        name: entry["name"].as_str().unwrap_or_default().to_owned(),
                        linked: entry["linked"] == true,
                        caller: false,
                        coordinator_host: entry["coordinator_host"] == true,
                        master: entry["master"] == true,
                        enrolled_ms: entry["enrolled_ms"].as_i64().unwrap_or(0),
                        plugins,
                    });
                }
                let current_gen = KEPT_ANSWERS
                    .lock()
                    .unwrap()
                    .generations
                    .get("plugin_offers")
                    .copied()
                    .unwrap_or_default();
                if current_gen == generation {
                    *KEPT_OFFERS.lock().unwrap() =
                        Some((generation, std::time::Instant::now(), remote.clone()));
                }
            }
            remote
        }
    };
    workers.extend(remote);
    offers::order(&mut workers);
    Some(workers)
}

/// Sends a single method call to another owner worker by its id.
pub(crate) fn call_worker(
    worker_id: &str,
    method: &str,
    params: Value,
    caller: Option<Value>,
) -> Result<Value> {
    let link = link().context(UNLINKED)?;
    let mut call = on_worker(worker_id, method, params);
    call.caller = caller;
    send(&link, call)
}

/// Installs fleet service discovery and routing hooks for people's shared
/// services on the admin's worker so people keep voice when it runs on another
/// of the owner's computers (`shared_services::serves` and `Counts` stay here).
pub(crate) fn install_shared_services() {
    use vendetta_base::link::offers::{self, ServicePick, SessionPick};
    vendetta_people::people::shared_services::install_fleet(
        || {
            let mut local = vendetta_plugins::services::listing();
            if let Some(workers) = plugin_offers() {
                let remote = offers::merge_services(&workers);
                merge_into_local_services(&mut local, remote);
            }
            local
        },
        |service, method, args, on_behalf, deadline, stop| {
            let Some(workers) = plugin_offers() else {
                return vendetta_plugins::services::call_as_worker(
                    service, method, args, on_behalf, deadline, stop,
                );
            };
            let call_args = if args.is_null() {
                json!({})
            } else {
                args.clone()
            };
            let mut params = json!({"service": service, "method": method, "args": call_args});
            if let Some(d) = deadline {
                params["deadline_ms"] = json!(d.as_millis() as u64);
            }
            let caller = serde_json::to_value(vendetta_protocol::Caller {
                kind: vendetta_protocol::CallerKind::Worker,
                plugin: None,
                on_behalf: on_behalf.map(str::to_owned),
            })?;
            match offers::pick_service_with_session(
                &workers,
                sessions(),
                service,
                method,
                &call_args,
            ) {
                SessionPick::Pinned(target) if target.worker_id.is_empty() => {
                    vendetta_plugins::services::call_as_worker(
                        service, method, args, on_behalf, deadline, stop,
                    )
                }
                SessionPick::Pinned(target) => {
                    call_worker(&target.worker_id, "service_call", params, Some(caller))
                }
                SessionPick::Away { message, .. } => bail!("worker_unreachable: {message}"),
                SessionPick::Gone => bail!("service_gone: its plugin stopped"),
                SessionPick::Normal(ServicePick::Linked(targets)) => {
                    let invoke = |target: &offers::ServiceTarget| {
                        if target.worker_id.is_empty() {
                            vendetta_plugins::services::call_as_worker(
                                service,
                                method,
                                args.clone(),
                                on_behalf,
                                deadline,
                                stop,
                            )
                        } else {
                            call_worker(
                                &target.worker_id,
                                "service_call",
                                params.clone(),
                                Some(caller.clone()),
                            )
                        }
                    };
                    if targets[0].method.fill && targets.len() > 1 {
                        let mut merged: Option<Value> = None;
                        let mut first_err = None;
                        for target in &targets {
                            match invoke(target) {
                                Ok(answer) => {
                                    merged = Some(match merged {
                                        Some(acc) => offers::fill(acc, answer),
                                        None => answer,
                                    });
                                }
                                Err(err) if first_err.is_none() => first_err = Some(err),
                                Err(_) => {}
                            }
                        }
                        match merged {
                            Some(value) => Ok(value),
                            None => Err(first_err.unwrap_or_else(|| {
                                anyhow::anyhow!("service_unknown: no service {service}")
                            })),
                        }
                    } else {
                        let target = &targets[0];
                        let answer = invoke(target)?;
                        if let Some(id) = offers::session_id(&target.method, &call_args, &answer) {
                            sessions().pin(service, id, &target.worker_id);
                        }
                        Ok(answer)
                    }
                }
                SessionPick::Normal(ServicePick::Away { message, .. }) => {
                    bail!("worker_unreachable: {message}")
                }
                SessionPick::Normal(ServicePick::None) => {
                    vendetta_plugins::services::call_as_worker(
                        service, method, args, on_behalf, deadline, stop,
                    )
                }
            }
        },
    );
}

/// Adds remote services/methods from `remote` into `local` without overriding
/// methods already declared locally.
pub(crate) fn merge_into_local_services(
    local: &mut vendetta_protocol::rpc::plugins::ServiceList,
    remote: vendetta_protocol::rpc::plugins::ServiceList,
) {
    for service in remote.services {
        if let Some(existing) = local.services.iter_mut().find(|s| s.name == service.name) {
            for event in service.events {
                if !existing.events.contains(&event) {
                    existing.events.push(event);
                }
            }
            for method in service.methods {
                if !existing.methods.iter().any(|m| m.name == method.name) {
                    existing.methods.push(method);
                }
            }
        } else {
            local.services.push(service);
        }
    }
    local.services.sort_by(|a, b| a.name.cmp(&b.name));
    for mut away in remote.away {
        if let Some(existing) = local.services.iter().find(|s| s.name == away.service) {
            away.methods
                .retain(|m| !existing.methods.iter().any(|em| em.name == *m));
        }
        if !away.methods.is_empty() {
            local.away.push(away);
        }
    }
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
    ALONE.lock().unwrap().hear();
    forget_kept(Some(&event));
    // Another worker's projects changed, or the coordinator's: synced again.
    if event == Event::Projects {
        vendetta_projects::projects::registry::want_sync();
    }
    // The coordinator's workers changed: their list is asked again.
    if event == Event::Workers {
        super::coordinator::want_workers();
    }
    // Its groups changed, which no worker passes on: their keeper alone tells of them.
    let of_groups = match &event {
        Event::Groups => true,
        Event::ChatLog { worker } => worker == vendetta_protocol::rpc::chat_log::COORDINATOR,
        _ => false,
    };
    if passed_on(&event) || of_groups && vendetta_agents::agents::group_keeper::kept().is_some() {
        (hooks.deliver)(&event);
    }
}

/// A worker left the fleet for good: its timers and prompts are read again, and
/// are nobody's now. While it was only away they were kept.
pub fn left(hooks: &Hooks) {
    for event in [Event::Alerts, Event::Prompts] {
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
        Event::Harnesses,
        Event::Secrets {
            changed: vec![Changed::Requests],
        },
    ] {
        (hooks.deliver)(&event);
    }
    // The coordinator's groups can be read now, or not any more; what it told meanwhile is lost.
    // One that has left the coordinator shows its own again.
    if vendetta_agents::agents::group_keeper::kept().is_some() {
        vendetta_agents::agents::group_keeper::bring();
        let worker = vendetta_protocol::rpc::chat_log::COORDINATOR.to_owned();
        for event in [Event::Groups, Event::ChatLog { worker }] {
            (hooks.deliver)(&event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A worker's event overtakes the answer that still names none: what the event is
    /// about is asked for, and not passed over.
    #[test]
    fn an_answer_older_than_another_workers_event_leaves_no_worker_alone() {
        let mut alone = Alone {
            since: None,
            heard: 0,
        };
        let asked = alone.heard;
        alone.hear();
        alone.told(true, asked);
        assert!(!alone.now());
        alone.told(true, alone.heard);
        assert!(alone.now());
        alone.hear();
        assert!(!alone.now());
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

        // launch_options is kept until Event::Workers invalidates it.
        let Some((key, Err(gen1))) = kept("launch_options", &json!({})) else {
            panic!("launch_options should be kept");
        };
        keep(key, gen1, &answer);
        assert!(matches!(
            kept("launch_options", &json!({})),
            Some((_, Ok(_)))
        ));
        forget_kept(Some(&Event::Agents));
        assert!(matches!(
            kept("launch_options", &json!({})),
            Some((_, Ok(_)))
        ));
        forget_kept(Some(&Event::Workers));
        assert!(matches!(
            kept("launch_options", &json!({})),
            Some((_, Err(_)))
        ));
    }

    #[test]
    fn working_elsewhere_cached_reads_kept_listing_without_network_and_fails_safe() {
        let _instance = vendetta_instance::Instance::new("working-cached").enter();
        let w1_id = "00112233aabbccdd";
        let w2_id = "8899aabbccddeeff";
        let w1 = std::collections::HashSet::from([w1_id.to_owned()]);
        let w1_w2 = std::collections::HashSet::from([w1_id.to_owned(), w2_id.to_owned()]);

        // Cold cache with no link fails safe (returns None without touching network).
        assert_eq!(working_elsewhere_cached(&w1), None);

        // Populated cache returns working agents on w1 without any coordinator link.
        let Some((key, Err(generation))) = kept("list_agents", &json!({})) else {
            panic!("list_agents should be cacheable");
        };
        let run_conv = vendetta_protocol::conversation_key("b", "claude", 1, "100", "c1");
        let run_proc = vendetta_protocol::process_key("b", "claude", 1, "100");
        let idle_conv = vendetta_protocol::conversation_key("b", "claude", 2, "200", "c2");
        let idle_proc = vendetta_protocol::process_key("b", "claude", 2, "200");
        let listing: Listed = (
            vec![(
                w1_id.into(),
                "mac".into(),
                json!({
                    "agents": [
                        {
                            "state": "running",
                            "conversation_key": run_conv,
                            "process_key": run_proc,
                        },
                        {
                            "state": "idle",
                            "conversation_key": idle_conv,
                            "process_key": idle_proc,
                        },
                    ]
                }),
            )],
            Vec::new(),
        );
        keep(key, generation, &listing);
        let found = working_elsewhere_cached(&w1).expect("cached listing answered w1");
        let conv = vendetta_protocol::worker_key(w1_id, &run_conv).unwrap();
        let proc = vendetta_protocol::worker_key(w1_id, &run_proc).unwrap();
        let idle = vendetta_protocol::worker_key(w1_id, &idle_conv).unwrap();
        assert!(found.contains(&conv), "found: {found:?}");
        assert!(found.contains(&proc), "found: {found:?}");
        assert!(!found.contains(&idle), "found: {found:?}");

        // A needed worker absent from the cached listing fails safe.
        assert_eq!(working_elsewhere_cached(&w1_w2), None);

        // After Event::Agents invalidates the cache, cached check fails safe again.
        forget_kept(Some(&Event::Agents));
        assert_eq!(working_elsewhere_cached(&w1), None);
    }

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
}
