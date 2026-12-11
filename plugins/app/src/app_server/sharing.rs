//! People, sharing, sandbox projects, hosts, and shares from the app
//! (docs/app-protocol.md, "People" through "Shares"): each request is one worker
//! method, carried out by this person's own worker. The admin's devices alone
//! manage people and what they get; every device reads the overview and lists
//! people, for the share sheet. The worker's `people`, `shares`, and `jobs`
//! events reach every device as the app's own, and with `sharing` and
//! `sandboxes` they push `people_overview` again.

use super::{CALL_TIMEOUT, Shared, client, resubscribe, spawn_request};
use crate::app_wire as wire;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Slow worker methods: a job starts at once, but reaching another
/// person's worker over its link takes longer than a local read.
const PEER_TIMEOUT: Duration = Duration::from_secs(75);
/// How often the admin flag and lists are read again without an event.
#[cfg_attr(test, allow(dead_code))]
const RECHECK: Duration = Duration::from_secs(60);

const ADMIN_ONLY: &str = "admin_only: Only the admin's devices can do this.";

/// One request: `people`, `sharing`, `projects`, `hosts`, `shares`, `jobs`,
/// or `workers`.
pub(super) fn request(
    shared: &Arc<Shared>,
    connection: u64,
    kind: &str,
    request: String,
    frame: wire::ActionRequest,
) -> Result<()> {
    let action = frame.action.unwrap_or_default();
    let args = match frame.args {
        Value::Null => json!({}),
        args @ Value::Object(_) => args,
        _ => bail!("Arguments must be an object"),
    };
    let admin = shared.admin.load(Ordering::Acquire);
    // A refusal here is the request's answer, as the worker's would be.
    let planned = call(kind, &action, &args, admin);
    let shape = (kind.to_owned(), action.clone());
    spawn_request(shared, connection, kind, request, action, move |worker| {
        // The flag may predate the worker knowing it is the admin: read it
        // once more before refusing.
        let planned = match planned {
            Err(error) if !admin && error.to_string() == ADMIN_ONLY && read_admin(worker) => {
                call(&shape.0, &shape.1, &args, true)
            }
            planned => planned,
        };
        let (method, mut arguments) = planned?;
        let own = worker.hub.lock().own_worker().map(|own| own.name.clone());
        let answered = answering(&mut arguments, own);
        let timeout = if matches!(method, "people" | "shares" | "sharing_set") {
            CALL_TIMEOUT
        } else {
            PEER_TIMEOUT
        };
        let value = client(worker)?.call_timeout(method, arguments, timeout)?;
        let mut value = result(worker, &shape.0, &shape.1, value);
        // Which worker's hosts these are, for a client asking every worker.
        if shape.0 == "hosts"
            && matches!(shape.1.as_str(), "options" | "list")
            && let Some(name) = answered
        {
            value["worker"] = json!(name);
        }
        Ok(value)
    })
}

/// The worker method behind an app action, and its arguments. Refused
/// locally, sending nothing, when the device may not ask it.
fn call(kind: &str, action: &str, args: &Value, admin: bool) -> Result<(&'static str, Value)> {
    let text = |key: &str| -> Result<String> {
        args[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .with_context(|| format!("Missing {key}"))
    };
    // A plan travels as the opaque text its `*_plan` gave.
    let plan = || -> Result<Value> {
        serde_json::from_str(args["plan"].as_str().context("Missing plan")?).context("Invalid plan")
    };
    let picked = |fields: &[&str]| -> Value {
        let mut out = json!({});
        for field in fields {
            if let Some(value) = args.get(*field).filter(|value| !value.is_null()) {
                out[*field] = value.clone();
            }
        }
        out
    };
    match kind {
        "people" => {
            if !matches!(action, "list" | "overview") {
                ensure!(admin, ADMIN_ONLY);
            }
            Ok(match action {
                "list" => ("people", json!({})),
                "overview" => ("people_overview", json!({})),
                "add" => ("people_add", picked(&["name", "display_name"])),
                "connect" => ("people_connect", json!({"name": text("name")?})),
                "rename" => (
                    "people_rename",
                    json!({"name": text("name")?, "display_name": text("display_name")?}),
                ),
                "master" => (
                    "people_master",
                    json!({"name": text("name")?,
                           "on": args["on"].as_bool().context("Missing on")?}),
                ),
                "update" => ("people_update", picked(&["name"])),
                "remove_plan" => ("people_remove_plan", json!({"name": text("name")?})),
                "remove" => ("people_remove", json!({"plan": plan()?})),
                _ => bail!("Unsupported people action"),
            })
        }
        "sharing" => {
            ensure!(admin, ADMIN_ONLY);
            Ok(match action {
                "set" => (
                    "sharing_set",
                    json!({"to": text("to")?, "what": text("what")?,
                           "on": args["on"].as_bool().context("Missing on")?}),
                ),
                "login" => (
                    "sharing_set",
                    json!({"to": text("to")?, "what": "claude", "login": text("login")?}),
                ),
                "sources" => (
                    "sharing_sources",
                    json!({"kind": text("kind")?, "to": text("to")?}),
                ),
                "search" => {
                    let mut call = json!({"query": args["query"].as_str().unwrap_or_default(),
                                          "to": text("to")?});
                    if let Some(limit) = args["limit"].as_u64() {
                        call["limit"] = json!(limit);
                    }
                    ("sharing_search", call)
                }
                _ => bail!("Unsupported sharing action"),
            })
        }
        "projects" => {
            if args.get("person").is_some_and(|value| !value.is_null()) {
                ensure!(admin, ADMIN_ONLY);
            }
            let sandbox = |method| Ok((method, picked(&["person", "name", "ref"])));
            match action {
                "list" => Ok(("sandbox_projects", picked(&["person"]))),
                "create" => Ok((
                    "sandbox_project_create",
                    picked(&["person", "from", "make_git", "host", "runtime", "size"]),
                )),
                // What a new project can run on here: container, VM, micro VM.
                "runtimes" => Ok(("sandbox_runtimes", json!({}))),
                "start" => sandbox("sandbox_start"),
                "stop" => sandbox("sandbox_stop"),
                "recreate" => Ok(("sandbox_recreate", picked(&["person", "name", "stop"]))),
                "fetch" => sandbox("sandbox_fetch"),
                "update" => sandbox("sandbox_update"),
                "remove_plan" => Ok((
                    "sandbox_project_remove_plan",
                    json!({"person": args["person"], "name": text("name")?,
                           "delete_folder": args["delete_folder"].as_bool().unwrap_or(false)}),
                )),
                // In the person's Vendetta whose plan it is, as remove_plan was.
                "remove" => Ok((
                    "sandbox_project_remove",
                    json!({"person": args["person"], "plan": plan()?}),
                )),
                // A create a restart cut off, or that failed: finished from its record.
                "finish" => Ok(("sandbox_project_finish", picked(&["person", "name"]))),
                _ => bail!("Unsupported projects action"),
            }
        }
        // Hosts a worker makes as VMs: on this one, or on the fleet's worker
        // `at` names.
        "hosts" => {
            ensure!(admin, ADMIN_ONLY);
            let named = |method| Ok((method, picked(&["name", "at"])));
            match action {
                "options" => Ok(("host_options", picked(&["at"]))),
                "list" => Ok(("host_list", picked(&["at"]))),
                "create" => Ok((
                    "host_create",
                    picked(&["name", "kind", "size", "tags", "at"]),
                )),
                "start" => named("host_start"),
                "stop" => named("host_stop"),
                "update" => named("host_update"),
                "destroy" => named("host_destroy"),
                _ => bail!("Unsupported hosts action"),
            }
        }
        "shares" => Ok(match action {
            "list" => ("shares", json!({})),
            // Only a whole sandbox project is shared, with one level of access.
            "share" => (
                "share",
                json!({"project": text("project")?, "person": text("person")?}),
            ),
            "unshare" => ("unshare", json!({"id": text("id")?})),
            "leave" => ("leave_share", json!({"id": text("id")?})),
            _ => bail!("Unsupported shares action"),
        }),
        "jobs" => match action {
            "list" => Ok(("jobs", picked(&["at"]))),
            _ => bail!("Unsupported jobs action"),
        },
        // The icons the coordinator keeps: a worker passes it on.
        "workers" => {
            ensure!(admin, ADMIN_ONLY);
            match action {
                "set_icon" => Ok((
                    "worker_set_icon",
                    json!({"id": text("id")?, "icon": args["icon"].as_str()}),
                )),
                _ => bail!("Unsupported workers action"),
            }
        }
        _ => bail!("Unsupported request"),
    }
}

/// The worker that answers a call: its `at`, else this one (none without a
/// coordinator). An `at` naming this worker is dropped, since a client may
/// name the worker it is relayed through.
fn answering(arguments: &mut Value, own: Option<String>) -> Option<String> {
    if own.is_some() && arguments["at"].as_str() == own.as_deref() {
        arguments.as_object_mut().map(|args| args.remove("at"));
    }
    arguments["at"].as_str().map(str::to_owned).or(own)
}

/// Reads this person's admin flag from the worker's `people` and keeps it.
fn read_admin(shared: &Shared) -> bool {
    client(shared)
        .and_then(|client| client.call_timeout("people", json!({}), CALL_TIMEOUT))
        .is_ok_and(|value| store_admin(shared, &value))
}

/// Keeps the admin flag a `people` reply gives, and returns it.
fn store_admin(shared: &Shared, people: &Value) -> bool {
    let admin = people["me"]["admin"].as_bool().unwrap_or(false);
    shared.admin.store(admin, Ordering::Release);
    admin
}

/// A worker reply as the app takes it: people marked with this device's
/// person, plans as opaque text, received shares with their groups here.
fn result(shared: &Shared, kind: &str, action: &str, value: Value) -> Value {
    match (kind, action) {
        ("people", "list") => people(&value),
        ("people", "overview") => overview(&value),
        (_, "remove_plan") => {
            let mut plan = json!({"plan": value["plan"].to_string(), "lines": value["lines"]});
            // A project's: what would be lost, and whether its folder is the person's to keep.
            for field in ["warnings", "folder", "folder_optional", "delete_folder"] {
                if let Some(found) = value.get(field) {
                    plan[field] = found.clone();
                }
            }
            plan
        }
        ("shares", "list") => shares(shared, &value),
        ("projects", "list") => projects(shared, value),
        ("jobs", "list") => jobs(&value),
        _ => value,
    }
}

/// `sandbox_projects` as the app lists it: each share by its person's
/// display name, as the share sheet shows it.
fn projects(shared: &Shared, mut value: Value) -> Value {
    let names: std::collections::HashMap<String, String> = client(shared)
        .and_then(|client| client.call_timeout("people", json!({}), CALL_TIMEOUT))
        .ok()
        .and_then(|people| people["people"].as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|person| {
            Some((
                person["name"].as_str()?.to_owned(),
                person["display_name"].as_str()?.to_owned(),
            ))
        })
        .collect();
    for project in value["projects"].as_array_mut().into_iter().flatten() {
        let shares: Vec<wire::ShareTo> = project["shares"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|share| {
                let person = share["person"].as_str()?;
                Some(wire::ShareTo {
                    id: share["id"].as_str()?.to_owned(),
                    name: names
                        .get(person)
                        .cloned()
                        .unwrap_or_else(|| person.to_owned()),
                })
            })
            .collect();
        project["shares"] = json!(shares);
    }
    value
}

/// `people {}` as the app lists it: this person first, marked `me`.
fn people(value: &Value) -> Value {
    let mut people = Vec::new();
    if let Some(me) = value["me"].as_object() {
        people.push(
            json!({"name": me.get("name"), "display_name": me.get("display_name"),
            "admin": me.get("admin").and_then(Value::as_bool).unwrap_or(false),
            "me": true, "state": "linked"}),
        );
    }
    for person in value["people"].as_array().into_iter().flatten() {
        people.push(
            json!({"name": person["name"], "display_name": person["display_name"],
            "admin": person["admin"].as_bool().unwrap_or(false), "me": false,
            "state": person["state"].as_str().unwrap_or("unreachable")}),
        );
    }
    let people: Vec<wire::Person> = people
        .into_iter()
        .filter_map(|person| serde_json::from_value(person).ok())
        .collect();
    json!({"people": people})
}

/// `jobs {}` as the app lists it. A job the app's types cannot carry is
/// logged by kind and id, never dropped without a word.
fn jobs(value: &Value) -> Value {
    let jobs: Vec<wire::Job> = value["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|job| {
            // What a finished job made that the app shows: how an added
            // person connects a device.
            let mut job = job.clone();
            if let Some(connect) = job["result"]["connect"].as_object().cloned() {
                job["connect"] = Value::Object(connect);
            }
            job
        })
        .filter_map(
            |job| match serde_json::from_value::<wire::Job>(job.clone()) {
                Ok(job) => Some(job.labelled()),
                Err(_) => {
                    eprintln!(
                        "app: left out a job the app cannot read: kind {}, id {}",
                        job["kind"].as_str().unwrap_or("?"),
                        job["id"].as_str().unwrap_or("?"),
                    );
                    None
                }
            },
        )
        .collect();
    json!({"jobs": jobs})
}

/// `people_overview {}` as the app takes it: its jobs in words, and nothing
/// the app's types cannot carry. One it cannot read at all is logged and
/// sent as the worker gave it, never dropped without a word.
fn overview(value: &Value) -> Value {
    let mut value = value.clone();
    if value.get("jobs").is_some() {
        value["jobs"] = jobs(&value)["jobs"].take();
    }
    match serde_json::from_value::<wire::PeopleOverview>(value.clone()) {
        Ok(overview) => json!(overview),
        Err(error) => {
            eprintln!("app: the people overview does not match the app's types: {error}");
            value
        }
    }
}

/// `shares {}` with each received project's group here.
fn shares(shared: &Shared, value: &Value) -> Value {
    let mut hub = shared.hub.lock();
    let given: Vec<wire::Share> = value["given"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|share| serde_json::from_value(share.clone()).ok())
        .collect();
    let received: Vec<wire::ReceivedShare> = value["received"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|share| {
            let mut share = share.clone();
            // Each received project is a group here, agents or not, so the
            // person can see it and start one there.
            if let (Some(person), Some(project)) =
                (share["person"].as_str(), share["project"].as_str())
            {
                let key = crate::shared_project(person, project);
                let by = share["by"].as_str().unwrap_or(person).to_owned();
                match hub.received_group(&key, &by) {
                    Ok(group) => share["group"] = json!(group),
                    Err(error) => eprintln!("app: no group for a received project: {error:#}"),
                }
            }
            serde_json::from_value(share).ok()
        })
        .collect();
    let current = value["received"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|share| {
            Some(crate::shared_project(
                share["person"].as_str()?,
                share["project"].as_str()?,
            ))
        })
        .collect();
    hub.keep_received(&current);
    drop(hub);
    shared.hub.changed.notify_all();
    json!(wire::Shares { given, received })
}

/// Sends every device the worker's `people`, `shares`, and `jobs` changes,
/// and `people_overview` after any of them, `sharing`, or `sandboxes`; keeps
/// the admin flag current. A `projects` change renames the groups of
/// renamed records and tells devices to read `agents projects` again.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn watch(shared: Arc<Shared>) -> Result<()> {
    use vendetta_protocol::{Event, Topic};
    thread::Builder::new()
        .name("app-sharing".into())
        .spawn(move || {
            let mut events: Option<vendetta_protocol::Client> = None;
            let mut checked: Option<Instant> = None;
            // `people` not yet read on this connection: tried every second until it is.
            let mut people_due = true;
            let mut last: [Option<String>; 4] = [None, None, None, None];
            while !shared.stop.load(Ordering::Acquire) {
                let Some(fresh) = resubscribe(
                    &shared,
                    &mut events,
                    &[
                        Topic::People,
                        Topic::Shares,
                        Topic::Jobs,
                        Topic::Sandboxes,
                        Topic::Sharing,
                        Topic::Projects,
                    ],
                ) else {
                    continue;
                };
                if fresh {
                    checked = None;
                    people_due = true;
                }
                let client = events.as_ref().expect("connected");
                let mut changed: Vec<Event> = match client.next_event(Duration::from_secs(1)) {
                    Ok(Some(event)) => vec![event],
                    Ok(None) if people_due => vec![Event::People],
                    Ok(None) if checked.is_some_and(|at| at.elapsed() < RECHECK) => continue,
                    Ok(None) => vec![Event::People, Event::Shares],
                    Err(_) => {
                        events = None;
                        continue;
                    }
                };
                changed.extend(client.drain_events().unwrap_or_default());
                if people_due && !changed.contains(&Event::People) {
                    changed.push(Event::People);
                }
                if checked.is_none() {
                    changed.push(Event::Shares);
                }
                checked = Some(Instant::now());
                let mut frames = Vec::new();
                if changed.contains(&Event::People)
                    && let Ok(value) = client.call_timeout("people", json!({}), CALL_TIMEOUT)
                {
                    people_due = false;
                    store_admin(&shared, &value);
                    let mut frame = people(&value);
                    frame["type"] = json!("people");
                    frames.push((0, frame));
                }
                if changed.contains(&Event::Shares)
                    && let Ok(value) = client.call_timeout("shares", json!({}), CALL_TIMEOUT)
                {
                    let mut frame = shares(&shared, &value);
                    frame["type"] = json!("shares");
                    frames.push((1, frame));
                }
                if changed.contains(&Event::Jobs)
                    && let Ok(value) = client.call_timeout("jobs", json!({}), CALL_TIMEOUT)
                {
                    let mut frame = jobs(&value);
                    frame["type"] = json!("jobs");
                    frames.push((2, frame));
                }
                // Anything People shows changed: the overview again, sent
                // only when it differs from the last.
                if [
                    Event::People,
                    Event::Shares,
                    Event::Jobs,
                    Event::Sandboxes,
                    Event::Sharing,
                ]
                .iter()
                .any(|event| changed.contains(event))
                    && let Ok(value) =
                        client.call_timeout("people_overview", json!({}), PEER_TIMEOUT)
                {
                    let frame = json!({"type": "people_overview", "value": overview(&value)});
                    frames.push((3, frame));
                }
                // A sandbox changed state: devices read their sandbox projects again.
                let sandboxes = changed.contains(&Event::Sandboxes);
                let projects = changed.contains(&Event::Projects)
                    && client
                        .call_timeout("list_projects", json!({}), CALL_TIMEOUT)
                        .is_ok_and(|value| {
                            let listed = super::projections::projects(&value);
                            let _ = shared.hub.lock().set_projects(&listed);
                            true
                        });
                if (frames.is_empty() && !sandboxes && !projects)
                    || shared.active.load(Ordering::Acquire) == 0
                {
                    // Nobody to tell; a device asks for each list when it connects.
                    last = [None, None, None, None];
                    continue;
                }
                let mut hub = shared.hub.lock();
                for (slot, frame) in frames {
                    let fingerprint = frame.to_string();
                    if last[slot].as_ref() != Some(&fingerprint) {
                        last[slot] = Some(fingerprint);
                        hub.emit(frame);
                    }
                }
                if sandboxes {
                    hub.emit(json!({"type": "sandboxes"}));
                }
                if projects {
                    hub.emit(json!({"type": "projects"}));
                }
                drop(hub);
                shared.hub.changed.notify_all();
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_admin_manages_people() {
        assert_eq!(
            call("people", "list", &json!({}), false).unwrap().0,
            "people"
        );
        for (kind, action, args) in [
            ("people", "add", json!({"name": "mira"})),
            ("people", "connect", json!({"name": "ana"})),
            ("people", "master", json!({"name": "ana", "on": false})),
            (
                "sharing",
                "set",
                json!({"to": "person:ana", "what": "claude", "on": true}),
            ),
            (
                "sharing",
                "sources",
                json!({"kind": "skill", "to": "everyone"}),
            ),
            (
                "sharing",
                "search",
                json!({"query": "git", "to": "person:ana"}),
            ),
            ("people", "remove", json!({"plan": "{}"})),
            ("projects", "list", json!({"person": "ana"})),
            (
                "projects",
                "create",
                json!({"person": "ana", "from": {"new": "x"}}),
            ),
        ] {
            let error = call(kind, action, &args, false).unwrap_err();
            assert_eq!(
                wire::Refusal::parse(&error.to_string()).map(|(reason, _)| reason),
                Some(wire::Refusal::AdminOnly),
                "{kind} {action}"
            );
            assert!(call(kind, action, &args, true).is_ok(), "{kind} {action}");
        }
        // A person's own sandbox projects need no admin.
        let (method, args) = call(
            "projects",
            "create",
            &json!({"from": {"new": "soup"}}),
            false,
        )
        .unwrap();
        assert_eq!(method, "sandbox_project_create");
        assert_eq!(args, json!({"from": {"new": "soup"}}));
    }

    #[test]
    fn a_new_project_takes_a_runtime_and_size() {
        let (method, args) = call(
            "projects",
            "create",
            &json!({"from": {"new": "soup"}, "runtime": "vm",
                    "size": {"cpus": 4, "memory": "8g", "disk": "40G"}, "other": 1}),
            false,
        )
        .unwrap();
        assert_eq!(method, "sandbox_project_create");
        assert_eq!(
            args,
            json!({"from": {"new": "soup"}, "runtime": "vm",
                   "size": {"cpus": 4, "memory": "8g", "disk": "40G"}})
        );
        assert_eq!(
            call("projects", "runtimes", &json!({}), false).unwrap(),
            ("sandbox_runtimes", json!({}))
        );
    }

    #[test]
    fn only_the_admin_makes_hosts_on_any_worker() {
        for (action, method, args, sent) in [
            ("options", "host_options", json!({}), json!({})),
            (
                "list",
                "host_list",
                json!({"at": "lab"}),
                json!({"at": "lab"}),
            ),
            (
                "create",
                "host_create",
                json!({"name": "box", "kind": "microvm", "size": {"cpus": 2},
                        "tags": ["gpu"], "at": "lab", "person": "ana"}),
                json!({"name": "box", "kind": "microvm", "size": {"cpus": 2},
                        "tags": ["gpu"], "at": "lab"}),
            ),
            (
                "start",
                "host_start",
                json!({"name": "box"}),
                json!({"name": "box"}),
            ),
            (
                "stop",
                "host_stop",
                json!({"name": "box", "at": "lab"}),
                json!({"name": "box", "at": "lab"}),
            ),
            (
                "update",
                "host_update",
                json!({"name": "box"}),
                json!({"name": "box"}),
            ),
            (
                "destroy",
                "host_destroy",
                json!({"name": "box"}),
                json!({"name": "box"}),
            ),
        ] {
            let error = call("hosts", action, &args, false).unwrap_err();
            assert_eq!(
                wire::Refusal::parse(&error.to_string()).map(|(reason, _)| reason),
                Some(wire::Refusal::AdminOnly),
                "{action}"
            );
            assert_eq!(
                call("hosts", action, &args, true).unwrap(),
                (method, sent),
                "{action}"
            );
        }
        assert!(call("hosts", "shell", &json!({"name": "box"}), true).is_err());
        // A worker's icon, the admin's only: passed on as set, none for its default.
        let error = call(
            "workers",
            "set_icon",
            &json!({"id": "a1", "icon": "cloud"}),
            false,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), ADMIN_ONLY);
        assert_eq!(
            call(
                "workers",
                "set_icon",
                &json!({"id": "a1", "icon": "cloud"}),
                true
            )
            .unwrap(),
            ("worker_set_icon", json!({"id": "a1", "icon": "cloud"}))
        );
        assert_eq!(
            call("workers", "set_icon", &json!({"id": "a1"}), true).unwrap(),
            ("worker_set_icon", json!({"id": "a1", "icon": null}))
        );
        // A refused destroy keeps its reason and the agents it names.
        let (reason, sentence) =
            wire::Refusal::parse("host_busy: agents run on box: fix-bug, docs. Stop them first")
                .unwrap();
        assert_eq!(reason, wire::Refusal::HostBusy);
        assert_eq!(
            sentence,
            "agents run on box: fix-bug, docs. Stop them first"
        );
    }

    #[test]
    fn hosts_name_the_worker_that_answered() {
        let mut here = json!({"at": "desk"});
        assert_eq!(
            answering(&mut here, Some("desk".into())).as_deref(),
            Some("desk")
        );
        assert_eq!(here, json!({}));
        let mut there = json!({"at": "lab"});
        assert_eq!(
            answering(&mut there, Some("desk".into())).as_deref(),
            Some("lab")
        );
        assert_eq!(there, json!({"at": "lab"}));
        assert_eq!(answering(&mut json!({}), None), None);
        assert_eq!(
            call("jobs", "list", &json!({"at": "lab"}), false).unwrap(),
            ("jobs", json!({"at": "lab"}))
        );
    }

    #[test]
    fn a_host_job_reaches_the_app_with_its_steps_in_words() {
        let listed = jobs(&json!({"jobs": [
            {"id": "j-1", "kind": "host_create", "target": "box", "step": "enroll",
             "steps": ["image", "disks", "boot", "enroll", "linked"], "state": "running",
             "started_ms": 5},
            {"id": "j-2", "kind": "host_destroy", "target": "box", "step": "forget",
             "steps": ["leave", "destroy", "forget"], "state": "done",
             "started_ms": 6, "ended_ms": 9},
        ]}));
        assert_eq!(listed["jobs"][0]["kind"], "host_create");
        assert_eq!(listed["jobs"][0]["step_label"], "Join the fleet");
        assert_eq!(
            listed["jobs"][0]["labels"],
            json!([
                "Get the host image",
                "Make its disks",
                "Start the VM",
                "Join the fleet",
                "Wait for its worker to link"
            ])
        );
        assert_eq!(listed["jobs"][1]["labels"][2], "Forget it");
    }

    #[test]
    fn a_claude_source_is_the_admins_to_choose() {
        let args = json!({"to": "person:ana", "login": "coordinator"});
        assert!(call("sharing", "login", &args, false).is_err());
        let (method, sent) = call("sharing", "login", &args, true).unwrap();
        assert_eq!(method, "sharing_set");
        assert_eq!(
            sent,
            json!({"to": "person:ana", "what": "claude", "login": "coordinator"})
        );
    }

    #[test]
    fn every_device_reads_the_overview() {
        assert_eq!(
            call("people", "overview", &json!({}), false).unwrap().0,
            "people_overview"
        );
        for action in ["instances", "pair", "share", "reload"] {
            assert!(call("people", action, &json!({"name": "ana"}), true).is_err());
        }
    }

    #[test]
    fn the_overview_reaches_the_app_as_the_shared_fixture_has_it() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../fixtures/kit/people_overview.json"
        ))
        .unwrap();
        let sent = overview(&fixture["overview"]);
        assert_eq!(
            sent["people"][1]["fix"],
            fixture["overview"]["people"][1]["fix"]
        );
        assert_eq!(sent["jobs"][0]["kind"], "people_add");
        assert_eq!(sent["jobs"][0]["step_label"], "Make their Master");
        assert_eq!(sent["everyone"], fixture["overview"]["everyone"]);
    }

    #[test]
    fn only_a_whole_project_is_shared() {
        let (method, args) = call(
            "shares",
            "share",
            &json!({"kind": "chat", "project": "groceries", "person": "ana", "role": "viewer",
                    "topic": "t1"}),
            false,
        )
        .unwrap();
        assert_eq!(method, "share");
        assert_eq!(args, json!({"project": "groceries", "person": "ana"}));
        assert!(
            call(
                "shares",
                "share",
                &json!({"person": "ana", "topic": "t1"}),
                false
            )
            .is_err()
        );
        assert!(
            call(
                "shares",
                "set_role",
                &json!({"id": "s-1", "role": "viewer"}),
                false
            )
            .is_err()
        );
        assert_eq!(
            call("shares", "unshare", &json!({"id": "s-1"}), false)
                .unwrap()
                .0,
            "unshare"
        );
        assert_eq!(
            call("shares", "leave", &json!({"id": "s-1"}), false)
                .unwrap()
                .0,
            "leave_share"
        );
    }

    #[test]
    fn plans_travel_as_opaque_text() {
        let (method, args) = call(
            "people",
            "remove",
            &json!({"plan": "{\"name\":\"ana\",\"hash\":\"x\"}"}),
            true,
        )
        .unwrap();
        assert_eq!(method, "people_remove");
        assert_eq!(args, json!({"plan": {"name": "ana", "hash": "x"}}));
        assert!(call("people", "remove", &json!({"plan": "not json"}), true).is_err());
    }

    #[test]
    fn people_mark_this_device_s_person() {
        let listed = people(&json!({
            "me": {"name": "ana", "display_name": "Ana", "admin": false},
            "people": [{"name": "georgi", "display_name": "Georgi", "admin": true, "state": "linked"},
                       {"name": "carol", "display_name": "Carol", "admin": false, "state": "unreachable"}],
        }));
        assert_eq!(
            listed,
            json!({"people": [
                {"name": "ana", "display_name": "Ana", "admin": false, "me": true, "state": "linked"},
                {"name": "georgi", "display_name": "Georgi", "admin": true, "me": false, "state": "linked"},
                {"name": "carol", "display_name": "Carol", "admin": false, "me": false, "state": "unreachable"},
            ]})
        );
    }

    #[test]
    fn a_job_on_the_admin_s_own_sandbox_before_its_first_step_reaches_the_app() {
        // As the worker's `jobs {}` gives a `people_add` just started.
        let listed = jobs(&json!({"jobs": [
            {"id": "j-1", "kind": "people_add", "person": null, "target": "mira",
             "step": null, "steps": ["user", "home", "worker"], "state": "running",
             "started_ms": 5},
            {"id": "j-2", "kind": "people_add", "person": null, "target": "ana",
             "step": "worker", "steps": ["user", "worker"], "state": "done",
             "started_ms": 1, "ended_ms": 4, "result": {"web_url": "http://x"}},
            {"id": "j-3", "kind": "not_a_kind", "target": "x", "steps": [],
             "state": "running", "started_ms": 0},
        ]}));
        assert_eq!(
            listed,
            json!({"jobs": [
                {"id": "j-1", "kind": "people_add", "target": "mira",
                 "steps": ["user", "home", "worker"],
                 "labels": ["User", "Home", "Start their Vendetta"], "step_label": "Starting",
                 "state": "running", "started_ms": 5},
                {"id": "j-2", "kind": "people_add", "target": "ana", "step": "worker",
                 "steps": ["user", "worker"], "labels": ["User", "Start their Vendetta"],
                 "step_label": "Start their Vendetta", "state": "done", "started_ms": 1,
                 "ended_ms": 4},
            ]})
        );
        assert_eq!(call("jobs", "list", &json!({}), false).unwrap().0, "jobs");
    }

    #[test]
    fn an_added_person_s_pairing_comes_with_their_job() {
        let listed = jobs(&json!({"jobs": [
            {"id": "j-1", "kind": "people_add", "person": null, "target": "mira",
             "step": "ready", "steps": ["user", "ready"], "state": "done", "started_ms": 1,
             "ended_ms": 2, "result": {"name": "mira", "web_url": "https://w/",
             "connect": {"url": "https://w/", "code": "ABCD-EFGH",
                         "qr": "https://w/#pair=ABCD-EFGH", "expires_ms": 9,
                         "invite": "Open https://w/ and enter ABCD-EFGH."}}},
            {"id": "j-2", "kind": "people_add", "person": null, "target": "ana",
             "step": "ready", "steps": ["ready"], "state": "done", "started_ms": 1,
             "result": {"name": "ana", "web_url": "https://w/", "connect": null}},
        ]}));
        assert_eq!(listed["jobs"][0]["connect"]["code"], "ABCD-EFGH");
        assert_eq!(
            listed["jobs"][0]["connect"]["qr"],
            "https://w/#pair=ABCD-EFGH"
        );
        // Their Vendetta did not link in time: no code, and the app offers a new one.
        assert!(listed["jobs"][1].get("connect").is_none());
        assert!(listed["jobs"][0].get("result").is_none());
    }

    #[test]
    fn another_person_s_project_is_removed_and_finished_in_their_vendetta() {
        let (method, args) = call(
            "projects",
            "remove",
            &json!({"person": "qa2", "plan": "\"qa2-proj:0:abc\""}),
            true,
        )
        .unwrap();
        assert_eq!(method, "sandbox_project_remove");
        assert_eq!(args["person"], "qa2");
        let (method, args) = call(
            "projects",
            "finish",
            &json!({"person": "qa2", "name": "qa2-proj"}),
            true,
        )
        .unwrap();
        assert_eq!(method, "sandbox_project_finish");
        assert_eq!(args, json!({"person": "qa2", "name": "qa2-proj"}));
        // One's own needs no admin.
        assert!(call("projects", "finish", &json!({"name": "mine"}), false).is_ok());
        assert!(
            call(
                "projects",
                "finish",
                &json!({"person": "qa2", "name": "x"}),
                false
            )
            .is_err()
        );
    }
}
