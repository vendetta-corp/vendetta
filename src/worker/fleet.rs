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

use crate::control::methods::Control;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, mpsc::Receiver},
    time::Duration,
};
use vendetta_base::link::{Link, SCHEDULE_TIME, ask, link};
use vendetta_people::people::remote::{SECTIONS, extend, restore_id, sort_overview, text};
use vendetta_protocol::{Event, worker_identity};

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
const CALL_TIME: Duration = Duration::from_secs(660);

/// Calls by handle that may name another worker's agent or entry.
const BY_ID: &[&str] = &[
    "read_agent",
    "agent_place",
    "read_agent_messages",
    "prepare_agent_messages",
    "read_agent_progress",
    "read_agent_todos",
    "read_agent_question",
    "answer_agent_question",
    "read_agent_approval",
    "answer_agent_approval",
    "read_agent_dialog",
    "answer_agent_dialog",
    "send_message",
    "send_image",
    "stage_agent_file",
    "interrupt_agent",
    "close_agent",
    "kill_agent",
    "restart_agent",
    "close_idle_agent",
    "idle_agent_status",
    "wait_for_agent",
    "read_agent_history",
    "resume_agent",
    "agent_info",
    "read_agent_file_image",
    "agent_commands",
    "rename_agent",
    "screen",
];

/// Of [`BY_ID`], those only the owner makes of another worker's agent.
const OWNER_ONLY: &[&str] = &[
    "read_agent_file_image",
    "stage_agent_file",
    "answer_agent_approval",
    "answer_agent_dialog",
    "screen",
    "resume_agent",
];

/// Routes one call, or `None` for this worker to answer alone.
pub fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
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
        // Another worker's conversation is unknown here, never gone.
        anyhow::ensure!(
            name != "list_history" || named_elsewhere(args).is_empty(),
            "worker_unreachable: its worker is reached through the coordinator, and this host is not linked to it"
        );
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
        "list_history" => listing(control, &link, name, args, "entries", true).map(Some),
        "list_sandboxes" => sandboxes(control, &link, args).map(Some),
        "overview" => overview(control, &link, args).map(Some),
        "list_projects" => projects(control, &link, args).map(Some),
        "create_agent" => create(control, &link, args),
        "read_final" => final_text(&link, args),
        "launch_options" => options(control, &link, args).map(Some),
        "deliver_first" => by_key(&link, name, args, "agent"),
        "process_gone" => by_key(&link, name, args, "process_key"),
        _ if BY_ID.contains(&name) => by_id(control, &link, name, args),
        _ => Ok(None),
    }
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
            added.push(entry);
        }
    }
    extend(&mut local, list, added);
    local
}

/// This worker's Live Activities with every other linked worker's: an
/// agent's named by its wrapped conversation, any other's by its worker too.
pub fn live(mut local: Value) -> Value {
    let Some(link) = link() else {
        return local;
    };
    let mut added = Vec::new();
    for (id, _, result) in fleet(&link, "live", &json!({})) {
        for mut activity in result["activities"].as_array().cloned().unwrap_or_default() {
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

/// Another worker's alert `id` in this worker's listing: its own numbers
/// stay below 2^40, and each worker's land in their own range above, as
/// apps read ids as numbers (below 2^53).
fn alert_id(worker: &str, id: u64) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in worker.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    ((hash % 0x1fff) + 1) << 40 | (id & ((1 << 40) - 1))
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
    ask(
        link,
        "fleet_final",
        json!({"worker": worker, "params": args}),
        Duration::from_secs(70),
    )
    .map(Some)
}

vendetta_instance::instance_local! {
    /// When the coordinator last said no other worker is linked: listings ask
    /// the fleet again only [`ALONE_FOR`] later, or at once when another worker's
    /// event comes. Each listing asked it, a round trip of hundreds of
    /// milliseconds through the coordinator, when this worker was the fleet.
    static ALONE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
}
const ALONE_FOR: std::time::Duration = std::time::Duration::from_secs(10);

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
type Listed = (Vec<(String, String, Value)>, Vec<Unanswered>);

/// The coordinator's `fleet_list`: each linked worker's answer, and those
/// whose call failed. None while the coordinator last said this worker is
/// alone.
fn listed(link: &Arc<Link>, method: &str, args: &Value) -> Result<Listed> {
    if ALONE
        .lock()
        .unwrap()
        .is_some_and(|since| since.elapsed() < ALONE_FOR)
    {
        return Ok(Default::default());
    }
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
    let theirs = |field: &str| map.get(field).cloned().unwrap_or(Value::Null);
    let worker = json!({"id": id, "name": name, "pid": theirs("pid"), "pane": theirs("pane"),
        "window": theirs("window"), "session": theirs("tmux_session_id")});
    for field in ["pid", "pane_index", "window_index"] {
        if map.contains_key(field) {
            map.insert(field.into(), json!(0));
        }
    }
    for field in ["pane", "window", "window_name", "tmux_session_id"] {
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

/// `list_history` of conversations named by key: this worker's own, then
/// each other worker's asked of that worker by its keys, in one call per
/// worker, which finds one of any age while its transcript is kept, where the
/// fleet's listings hold only each worker's newest journals of the week. A
/// worker that cannot be asked fails the call: its conversation is unknown,
/// never gone.
fn named_history(control: &mut Control, link: &Arc<Link>, args: &Value) -> Result<Value> {
    let mut listing = control.call_inner("list_history", args.clone())?;
    let names: std::collections::HashMap<String, String> = enrolled().into_iter().collect();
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
            let answer = ask(
                link,
                "fleet_call",
                json!({"key": keys[0], "history": true, "method": "list_history",
                       "params": {"conversation_keys": inner}}),
                LISTING_TIME,
            )
            .with_context(|| format!("worker_unreachable: asking worker {id} for its history"))?;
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
    Ok(listing)
}

/// Whether `list_history` with `args` lists every conversation: no limit, no
/// chosen ones.
fn whole_history(args: &Value) -> bool {
    ["limit", "conversation_key", "conversation_keys"]
        .iter()
        .all(|field| args[field].is_null() || args[field] == json!([]))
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
    let mut added = Vec::new();
    let mut answered = Vec::new();
    for (id, name, result) in fleet(link, method, args) {
        for entry in result[list].as_array().cloned().unwrap_or_default() {
            added.push(adopt(control, &id, &name, entry, history));
        }
        answered.push(id);
    }
    // A whole history of a worker that answered names all its conversations:
    // pictures this worker drew for others of its are of deleted ones.
    if history && whole_history(args) {
        let listed: std::collections::HashSet<String> = added
            .iter()
            .filter_map(|entry| entry["conversation_key"].as_str().map(str::to_owned))
            .collect();
        vendetta_agents::agents::pictures::prune_workers(&answered, &listed);
    }
    extend(&mut listing, list, added);
    Ok(listing)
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
    for (id, name, result) in fleet(link, "overview", args) {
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
    sort_overview(&mut board);
    Ok(board)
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
        for mut project in result["projects"].as_array().cloned().unwrap_or_default() {
            let places: Vec<Value> = project["places"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|mut place| {
                    let own = text(&place, "place").to_owned();
                    // Its sandboxes are sandboxes on it; its own host is a host.
                    if own == vendetta_protocol::rpc::projects::HOST {
                        place["kind"] = json!("host");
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
    Ok(listing)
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
    let (worker, rest) =
        match vendetta_projects::places::parse(&place, |name| workers.contains(name)) {
            vendetta_projects::places::Place::Worker { worker, place } => (worker, place),
            vendetta_projects::places::Place::Own(own)
                if own == vendetta_protocol::rpc::projects::HOST
                    || vendetta_people::people::sandboxes::link::links()
                        .is_some_and(|links| links.get(own).is_some()) =>
            {
                return Ok(None);
            }
            vendetta_projects::places::Place::Own(other) => vendetta_projects::places::split(other),
        };
    // The owner's, or a manager's for its team: the agent joins it, muted,
    // as one the manager starts on its own worker does.
    let caller = control.creator();
    let manager = control.create_manager(args)?;
    if control.team_creator().is_none() {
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
    let result = ask(
        link,
        "fleet_create",
        json!({"worker": worker, "params": forwarded}),
        CALL_TIME,
    )?;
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
    if name == "resume_agent" {
        // Also the worker's own reconciler, resuming a declared agent it placed there.
        control.require_owner_or_worker(name)?;
    } else if OWNER_ONLY.contains(&name) {
        control.require_owner(name)?;
    }
    let mut forwarded = args.clone();
    if name == "send_message" {
        // Who sends it is this worker's to say, as for its sandboxes' agents.
        forwarded["origin"] = control.origin_for_sandbox(args.get("origin").cloned())?;
    }
    let host_id = args["id"].clone();
    let mut result = ask(
        link,
        "fleet_call",
        json!({"key": target.key, "history": target.history, "method": name, "params": forwarded}),
        CALL_TIME,
    )?;
    restore_id(&mut result, host_id);
    Ok(Some(result))
}

/// A call naming another worker's agent by its wrapped key in `field`,
/// such as a new agent's first message (`deliver_first`): that worker waits
/// for it and sends it, as it does for its own and its sandboxes' agents.
fn by_key(link: &Arc<Link>, name: &str, args: &Value, field: &str) -> Result<Option<Value>> {
    let Some(key) = args[field]
        .as_str()
        .filter(|key| worker_identity(key).is_some())
    else {
        return Ok(None);
    };
    ask(
        link,
        "fleet_call",
        json!({"key": key, "history": false, "method": name, "params": args}),
        CALL_TIME,
    )
    .map(Some)
}

/// A call for the Master, on the worker that runs it (`MasterPlace::Elsewhere`):
/// `start_master`, or the command feed's `master_feed`. Without the
/// coordinator, refused: that worker cannot be reached.
pub fn master_call(method: &str, params: Value) -> Result<Value> {
    let link = link().ok_or_else(|| {
        anyhow::anyhow!(
            "master_unreachable: the Master runs on another worker, and the coordinator is down"
        )
    })?;
    ask(
        &link,
        "fleet_master",
        json!({"method": method, "params": params}),
        CALL_TIME,
    )
}

/// A call about another worker's agent named by its wrapped `key`, on that
/// worker, which runs it as its owner's: the caller's rights are this
/// worker's to check first. Without the coordinator, refused.
pub fn agent_call(key: &str, method: &str, params: Value) -> Result<Value> {
    let link = link().ok_or_else(|| {
        anyhow::anyhow!(
            "worker_unreachable: this agent runs on another worker, and the coordinator is down"
        )
    })?;
    ask(
        &link,
        "fleet_call",
        json!({"key": key, "history": false, "method": method, "params": params}),
        CALL_TIME,
    )
}

/// Conversations of this worker's deleted here: the worker the coordinator's
/// app is relayed to deletes that app's chats of them (`fleet_chats_deleted`),
/// on a thread of its own, so no deletion waits on the link. Another worker's
/// or person's are theirs to tell. Keys not yet told wait for the next
/// deletion or link ([`retell_deleted`]).
pub fn tell_deleted(gone: &[String]) {
    let own = gone.iter().filter(|key| {
        worker_identity(key).is_none() && vendetta_protocol::peer_identity(key).is_none()
    });
    {
        let mut pending = UNTOLD.lock().unwrap_or_else(|p| p.into_inner());
        pending.extend(own.cloned());
        let over = pending.len().saturating_sub(UNTOLD_MAX);
        pending.drain(..over);
    }
    retell_deleted();
}

/// Tells the coordinator of deletions it has not heard of yet, when linked:
/// as the link comes up, and after each deletion.
pub fn retell_deleted() {
    if UNTOLD.lock().unwrap_or_else(|p| p.into_inner()).is_empty() {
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
                let told = tell_untold(|keys| {
                    ask(
                        &link,
                        "fleet_chats_deleted",
                        json!({"keys": keys}),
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
                let more = !UNTOLD.lock().unwrap_or_else(|p| p.into_inner()).is_empty();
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
fn tell_untold(mut send: impl FnMut(&[String]) -> Result<()>) -> Result<()> {
    loop {
        let chunk: Vec<String> = {
            let pending = UNTOLD.lock().unwrap_or_else(|p| p.into_inner());
            pending.iter().take(TELL_CHUNK).cloned().collect()
        };
        if chunk.is_empty() {
            return Ok(());
        }
        send(&chunk)?;
        // Forgets what was told, unless the oldest were dropped meanwhile.
        let mut pending = UNTOLD.lock().unwrap_or_else(|p| p.into_inner());
        for key in &chunk {
            if pending.front() == Some(key) {
                pending.pop_front();
            }
        }
    }
}

vendetta_instance::instance_local! {
    /// This worker's deleted conversations the coordinator has not heard of,
    /// oldest first; at most [`UNTOLD_MAX`], the oldest dropped past it.
    static UNTOLD: Mutex<std::collections::VecDeque<String>> =
        Mutex::new(std::collections::VecDeque::new());
}
vendetta_instance::instance_local! {
    /// A thread is telling the coordinator of them.
    static TELLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
}
/// The most keys one `fleet_chats_deleted` names, as the coordinator takes.
const TELL_CHUNK: usize = 256;
/// The most untold keys kept while the coordinator does not answer.
const UNTOLD_MAX: usize = 65_536;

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
            "{}: this schedule runs on another worker, and the coordinator is down",
            vendetta_protocol::rpc::coordinator::COORDINATOR_UNREACHABLE
        )
    })?;
    ask(
        &link,
        "fleet_schedule",
        json!({"worker": worker, "method": method, "params": params}),
        CALL_TIME,
    )
}

/// The fleet's change, told to this worker's subscribers.
pub fn delivered(hooks: &Hooks, event: Event) {
    // Another worker is there: listings ask the fleet again.
    *ALONE.lock().unwrap() = None;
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

/// The link went down or came up: listings change either way.
pub fn changed(hooks: &Hooks) {
    for event in [
        Event::Agents,
        Event::History,
        Event::Sandboxes,
        Event::Projects,
    ] {
        (hooks.deliver)(&event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let keys: Vec<String> = (0..600).map(|n| format!("claude:{n}")).collect();
        let mut gone = keys.clone();
        let session = vendetta_protocol::conversation_key("boot", "claude", 1, "1", "s");
        gone.push(vendetta_protocol::worker_key("00112233aabbccdd", &session).unwrap());
        // Unlinked: nothing is sent, and only this worker's own keys wait.
        tell_deleted(&gone);
        assert_eq!(UNTOLD.lock().unwrap().len(), 600);
        let mut sent = Vec::new();
        let failed = tell_untold(|chunk| {
            sent.push(chunk.to_vec());
            anyhow::ensure!(sent.len() < 2, "the coordinator is restarting");
            Ok(())
        });
        assert!(failed.is_err());
        assert_eq!(sent[0], keys[..256]);
        assert_eq!(
            UNTOLD.lock().unwrap().len(),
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
        assert!(UNTOLD.lock().unwrap().is_empty());
        // Unanswered for long, the oldest are dropped past the cap.
        let many: Vec<String> = (0..UNTOLD_MAX + 5).map(|n| format!("claude:{n}")).collect();
        tell_deleted(&many);
        let pending = UNTOLD.lock().unwrap();
        assert_eq!(pending.len(), UNTOLD_MAX);
        assert_eq!(pending.front().map(String::as_str), Some("claude:5"));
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
