//! This person as the worker knows them: the admin flag, from the worker's
//! `people`; each project another person shares with them, as a group here,
//! from its `shares`; and the owner's project pins (`projects` `pin`).

use super::{CALL_TIMEOUT, Lane, Shared, client, resubscribe, spawn_request};
use crate::app_wire as wire;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, atomic::Ordering};
use std::thread;
use std::time::{Duration, Instant};
use vendetta_protocol::rpc::chat_log::LogRow;
use vendetta_protocol::rpc::people::{ListSandboxes, PeopleList, SandboxList};

/// How often the admin flag and shares are read again without an event.
#[cfg_attr(test, allow(dead_code))]
const RECHECK: Duration = Duration::from_secs(60);

/// `projects` `pin`: the owner's pin of a project, by its name. A refusal
/// is the request's answer, as the worker's would be.
pub(super) fn request(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    request: String,
    frame: wire::ActionRequest,
) -> Result<()> {
    let action = frame.action.unwrap_or_default();
    let planned = pin_args(&action, &frame.args);
    spawn_request(
        shared,
        connection,
        Some(Lane::of(device)),
        "projects",
        request,
        action,
        move |worker| {
            let value = client(worker)?.call_timeout("set_pin", planned?, CALL_TIMEOUT)?;
            Ok(super::pinned(
                worker,
                serde_json::from_value(value).context("Unreadable pins from the worker")?,
            ))
        },
    )
}

/// `set_pin`'s arguments for a `projects` action.
fn pin_args(action: &str, args: &Value) -> Result<Value> {
    if action != "pin" {
        bail!("Unsupported projects action");
    }
    let project = args["project"]
        .as_str()
        .filter(|project| !project.is_empty())
        .context("Missing project")?;
    Ok(json!({"project": project,
              "pinned": args["pinned"].as_bool().context("Missing pinned")?,
              "before": args["before"].as_str().filter(|before| !before.is_empty())}))
}

/// Each project another person shares with this one, as a group here, agents
/// or not, so the person can see it and start one there.
fn received(shared: &Shared, shares: &Value) {
    let mut hub = shared.hub.lock();
    let mut current = HashSet::new();
    for share in shares["received"].as_array().into_iter().flatten() {
        let (Some(person), Some(project)) = (share["person"].as_str(), share["project"].as_str())
        else {
            continue;
        };
        let key = crate::shared_project(person, project);
        let from = wire::SharedFrom {
            by: share["by"].as_str().unwrap_or(person).to_owned(),
            // The worker names it on every share; one it cannot read takes no input.
            state: serde_json::from_value(share["state"].clone())
                .unwrap_or(wire::PeerState::Unreachable),
        };
        if let Err(error) = hub.received_group(&key, from) {
            eprintln!("app: no group for a received project: {error:#}");
        }
        current.insert(key);
    }
    hub.keep_received(&current);
    drop(hub);
    shared.hub.changed.notify_all();
}

/// Notes this person's display name from the worker's `people`.
fn named(shared: &Shared, people: &Value) {
    if let Some(name) = people["me"]["display_name"].as_str() {
        shared.hub.lock().me = Some(name.to_owned());
    }
}

/// Notes the other people of `people`, and the sandboxes of `list_sandboxes`:
/// whose a page is goes by their names.
fn page_people(shared: &Shared, people: &PeopleList) {
    let names = people.people.iter().map(|person| person.name.clone());
    shared.hub.lock().set_page_people(names.collect());
}

fn page_sandboxes(shared: &Shared, listed: SandboxList) {
    let others = listed.answered.into_iter().map(|worker| Some(worker.id));
    let mut answered: HashMap<_, BTreeSet<_>> = (others.chain([None]))
        .map(|worker| (worker, BTreeSet::new()))
        .collect();
    for sandbox in listed.sandboxes {
        let worker = sandbox.worker.map(|worker| worker.id);
        answered.entry(worker).or_default().insert(sandbox.name);
    }
    shared.hub.lock().set_page_sandboxes(answered);
}

/// Before `rows` are drawn: whose the messages of a shared chat are takes this person's name.
pub(super) fn know_me<'a>(shared: &Shared, rows: impl IntoIterator<Item = &'a LogRow>) {
    let mut rows = rows.into_iter();
    let lined = rows.any(|row| vendetta_protocol::sharing::read_sender(&row.text).is_some());
    if !lined || shared.hub.lock().me.is_some() {
        return;
    }
    let people = client(shared).and_then(|it| it.call_timeout("people", json!({}), CALL_TIMEOUT));
    // Without it each is said to be by who its line names.
    if let Ok(people) = people {
        named(shared, &people);
    }
}

/// Keeps the admin flag and the received projects' groups current, and on a
/// `projects` change renames the groups of renamed records and tells devices
/// to read `agents projects` again.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn watch(shared: Arc<Shared>) -> Result<()> {
    use vendetta_protocol::{Event, Topic};
    thread::Builder::new()
        .name("app-people".into())
        .spawn(move || {
            let mut events: Option<vendetta_protocol_rt::Client> = None;
            let mut checked: Option<Instant> = None;
            // `people` and the sandboxes not yet read on this connection: tried
            // every second until they are.
            let mut people_due = true;
            let mut sandboxes_due = true;
            while !shared.stop.load(Ordering::Acquire) {
                let Some(fresh) = resubscribe(
                    &shared,
                    &mut events,
                    &[
                        Topic::People,
                        Topic::Shares,
                        Topic::Projects,
                        Topic::Sandboxes,
                    ],
                ) else {
                    continue;
                };
                if fresh {
                    checked = None;
                    people_due = true;
                    sandboxes_due = true;
                }
                let client = events.as_ref().expect("connected");
                let wait = match checked {
                    Some(at) if !people_due && !sandboxes_due => {
                        RECHECK.saturating_sub(at.elapsed())
                    }
                    _ => Duration::from_secs(1),
                };
                let mut changed: Vec<Event> = match client.next_event(wait) {
                    Ok(Some(event)) => vec![event],
                    Ok(None) if people_due || sandboxes_due => Vec::new(),
                    Ok(None) if checked.is_some_and(|at| at.elapsed() < RECHECK) => continue,
                    Ok(None) => vec![Event::People, Event::Shares, Event::Sandboxes],
                    Err(_) => {
                        events = None;
                        continue;
                    }
                };
                changed.extend(client.drain_events().unwrap_or_default());
                if people_due && !changed.contains(&Event::People) {
                    changed.push(Event::People);
                }
                if sandboxes_due && !changed.contains(&Event::Sandboxes) {
                    changed.push(Event::Sandboxes);
                }
                if checked.is_none() {
                    changed.push(Event::Shares);
                }
                checked = Some(Instant::now());
                if changed.contains(&Event::People)
                    && let Ok(value) = client.call_timeout("people", json!({}), CALL_TIMEOUT)
                {
                    people_due = false;
                    let admin = value["me"]["admin"].as_bool().unwrap_or(false);
                    shared.admin.store(admin, Ordering::Release);
                    named(&shared, &value);
                    if let Ok(people) = serde_json::from_value(value) {
                        page_people(&shared, &people);
                    }
                }
                if changed.contains(&Event::Sandboxes)
                    && let Ok(listed) = client.request_timeout(&ListSandboxes {}, CALL_TIMEOUT)
                {
                    sandboxes_due = false;
                    page_sandboxes(&shared, listed);
                }
                if changed.contains(&Event::Shares)
                    && let Ok(value) = client.call_timeout("shares", json!({}), CALL_TIMEOUT)
                {
                    received(&shared, &value);
                }
                if changed.contains(&Event::Projects)
                    && let Ok(value) = client.call_timeout("list_projects", json!({}), CALL_TIMEOUT)
                {
                    let listed = super::projections::projects(&value);
                    let mut hub = shared.hub.lock();
                    let _ = hub.set_projects(&listed);
                    // Nobody to tell; a device asks for the list when it connects.
                    if shared.active.load(Ordering::Acquire) > 0 {
                        hub.emit(json!({"type": "projects"}));
                    }
                    drop(hub);
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_project_pin_goes_to_the_worker() {
        assert_eq!(
            pin_args(
                "pin",
                &json!({"project": "web", "pinned": true, "before": "ios", "other": 1})
            )
            .unwrap(),
            json!({"project": "web", "pinned": true, "before": "ios"})
        );
        assert_eq!(
            pin_args(
                "pin",
                &json!({"project": "web", "pinned": false, "before": ""})
            )
            .unwrap(),
            json!({"project": "web", "pinned": false, "before": null})
        );
        assert!(pin_args("pin", &json!({"pinned": true})).is_err());
        assert!(pin_args("pin", &json!({"project": "web"})).is_err());
        for action in ["list", "create", "remove", "runtimes"] {
            assert!(
                pin_args(action, &json!({"project": "web"})).is_err(),
                "{action}"
            );
        }
    }
}
