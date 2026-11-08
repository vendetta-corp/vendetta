//! People, container projects, shares, and the Claude login from the app
//! (docs/app-protocol.md, "People" through "Claude login"): each request is
//! one worker method, carried out by this person's own worker. The admin's
//! devices alone manage people and see the Claude login; every device lists
//! people, for the share sheet. The worker's `people`, `shares`, `jobs`, and
//! `claude_login` events reach every device as the app's own.

use super::{CALL_TIMEOUT, Shared, chats, client, spawn_request};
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

/// One request: `people`, `projects`, `shares`, or `claude_login`.
pub(super) fn request(
    shared: &Arc<Shared>,
    connection: u64,
    kind: &str,
    request: String,
    value: &Value,
) -> Result<()> {
    let action = value["action"].as_str().unwrap_or_default().to_owned();
    let args = match &value["args"] {
        Value::Null => json!({}),
        args @ Value::Object(_) => args.clone(),
        _ => bail!("Arguments must be an object"),
    };
    let admin = shared.admin.load(Ordering::Acquire);
    // A refusal here is the request's answer, as the worker's would be.
    let planned = call(kind, &action, &args, admin, &chats(shared));
    let shape = (kind.to_owned(), action.clone());
    spawn_request(shared, connection, kind, request, action, move |worker| {
        let (method, arguments) = planned?;
        let timeout = if matches!(method, "people" | "shares" | "claude_login") {
            CALL_TIMEOUT
        } else {
            PEER_TIMEOUT
        };
        let value = client(worker)?.call_timeout(method, arguments, timeout)?;
        Ok(result(worker, &shape.0, &shape.1, value))
    })
}

/// The worker method behind an app action, and its arguments. Refused
/// locally, sending nothing, when the device may not ask it.
fn call(
    kind: &str,
    action: &str,
    args: &Value,
    admin: bool,
    chats: &std::collections::HashMap<String, String>,
) -> Result<(&'static str, Value)> {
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
            if action != "list" {
                ensure!(admin, ADMIN_ONLY);
            }
            Ok(match action {
                "list" => ("people", json!({})),
                "instances" => ("instances", json!({})),
                "add" => ("instance_add", picked(&["name", "display_name"])),
                "pair" => ("instance_pair", json!({"name": text("name")?})),
                "update" => ("instance_update", picked(&["name"])),
                "remove_plan" => ("instance_remove_plan", json!({"name": text("name")?})),
                "remove" => ("instance_remove", json!({"plan": plan()?})),
                "rename" => (
                    "instance_rename",
                    json!({"name": text("name")?, "display_name": text("display_name")?}),
                ),
                _ => bail!("Unsupported people action"),
            })
        }
        "projects" => {
            if args.get("instance").is_some_and(|value| !value.is_null()) {
                ensure!(admin, ADMIN_ONLY);
            }
            let machine = |method| Ok((method, picked(&["instance", "name", "ref"])));
            match action {
                "list" => Ok(("container_projects", picked(&["instance"]))),
                "create" => Ok((
                    "container_project_create",
                    picked(&["instance", "from", "make_git"]),
                )),
                "start" => machine("machine_start"),
                "stop" => machine("machine_stop"),
                "recreate" => machine("machine_recreate"),
                "fetch" => machine("machine_fetch"),
                "update" => machine("machine_update"),
                "remove_plan" => Ok((
                    "container_project_remove_plan",
                    json!({"instance": args["instance"], "name": text("name")?,
                           "purge": args["purge"].as_bool().unwrap_or(false)}),
                )),
                "remove" => Ok((
                    "container_project_remove",
                    json!({"plan": plan()?, "force": args["force"].as_bool().unwrap_or(false)}),
                )),
                _ => bail!("Unsupported projects action"),
            }
        }
        "shares" => Ok(match action {
            "list" => ("shares", json!({})),
            "share" => {
                let mut out = picked(&["kind", "project", "person", "role"]);
                if let Some(topic) = args["topic"].as_str() {
                    let key = chats
                        .iter()
                        .find(|(_, chat)| chat.as_str() == topic)
                        .map(|(key, _)| key.clone())
                        .context("That chat has no agent conversation to share")?;
                    ensure!(
                        muxscope_protocol::peer_identity(&key).is_none(),
                        "share_none: This chat is shared with you; only its sharer shares it."
                    );
                    out["conversation_key"] = json!(key);
                }
                ("share", out)
            }
            "set_role" => (
                "set_share_role",
                json!({"id": text("id")?, "role": text("role")?}),
            ),
            "unshare" => ("unshare", json!({"id": text("id")?})),
            "leave" => ("leave_share", json!({"id": text("id")?})),
            _ => bail!("Unsupported shares action"),
        }),
        "claude_login" => {
            ensure!(admin, ADMIN_ONLY);
            Ok(("claude_login", json!({})))
        }
        _ => bail!("Unsupported request"),
    }
}

/// A worker reply as the app takes it: people marked with this device's
/// person, plans as opaque text, shares with their chats and groups here.
fn result(shared: &Shared, kind: &str, action: &str, value: Value) -> Value {
    match (kind, action) {
        ("people", "list") => people(&value),
        (_, "remove_plan") => json!({"plan": value["plan"].to_string(), "lines": value["lines"]}),
        ("shares", "list") => shares(shared, &value),
        _ => value,
    }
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

/// `shares {}` with each chat share's app chat, and each received project's group.
fn shares(shared: &Shared, value: &Value) -> Value {
    let chats = chats(shared);
    let hub = shared.hub.lock();
    let given: Vec<Value> = value["given"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|share| {
            let mut share = share.clone();
            if let Some(topic) = share["conversation_key"]
                .as_str()
                .and_then(|key| chats.get(key))
            {
                share["topic"] = json!(topic);
            }
            share
        })
        .collect();
    let received: Vec<Value> = value["received"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|share| {
            let mut share = share.clone();
            if let Some(topic) = share["conversation_key"]
                .as_str()
                .and_then(|key| chats.get(key))
            {
                share["topic"] = json!(topic);
            }
            if let (Some(person), Some(project)) =
                (share["person"].as_str(), share["project"].as_str())
                && let Some(group) = hub.group_of(&crate::shared_project(person, project))
            {
                share["group"] = json!(group);
            }
            share
        })
        .collect();
    let given: Vec<wire::Share> = given
        .into_iter()
        .filter_map(|share| serde_json::from_value(share).ok())
        .collect();
    let received: Vec<wire::ReceivedShare> = received
        .into_iter()
        .filter_map(|share| serde_json::from_value(share).ok())
        .collect();
    json!(wire::Shares { given, received })
}

/// Sends every device the worker's `people`, `shares`, `jobs`, and
/// `claude_login` changes, and keeps the admin flag current.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn watch(shared: Arc<Shared>) -> Result<()> {
    use muxscope_protocol::{Event, Topic};
    thread::Builder::new()
        .name("app-sharing".into())
        .spawn(move || {
            let mut events: Option<muxscope_protocol::Client> = None;
            let mut checked: Option<Instant> = None;
            let mut last: [Option<String>; 3] = [None, None, None];
            while !shared.stop.load(Ordering::Acquire) {
                if events
                    .as_ref()
                    .is_none_or(muxscope_protocol::Client::closed)
                {
                    events = muxscope_protocol::Client::connect(&shared.control, "messaging")
                        .and_then(|client| {
                            client.subscribe(&[
                                Topic::People,
                                Topic::Shares,
                                Topic::Jobs,
                                Topic::ClaudeLogin,
                            ])?;
                            Ok(client)
                        })
                        .ok();
                    if events.is_none() {
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                    checked = None;
                }
                let client = events.as_ref().expect("connected");
                let mut changed: Vec<Event> = match client.next_event(Duration::from_secs(1)) {
                    Ok(Some(event)) => vec![event],
                    Ok(None) if checked.is_some_and(|at| at.elapsed() < RECHECK) => continue,
                    Ok(None) => vec![Event::People, Event::Shares],
                    Err(_) => {
                        events = None;
                        continue;
                    }
                };
                changed.extend(client.drain_events().unwrap_or_default());
                checked = Some(Instant::now());
                let mut frames = Vec::new();
                if changed.contains(&Event::People)
                    && let Ok(value) = client.call_timeout("people", json!({}), CALL_TIMEOUT)
                {
                    shared.admin.store(
                        value["me"]["admin"].as_bool().unwrap_or(false),
                        Ordering::Release,
                    );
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
                    let jobs: Vec<wire::Job> = value["jobs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|job| serde_json::from_value(job.clone()).ok())
                        .collect();
                    frames.push((2, json!({"type": "jobs", "jobs": jobs})));
                }
                let login =
                    changed.contains(&Event::ClaudeLogin) && shared.admin.load(Ordering::Acquire);
                if (frames.is_empty() && !login) || shared.active.load(Ordering::Acquire) == 0 {
                    // Nobody to tell; a device asks when it connects.
                    last = [None, None, None];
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
                if login {
                    hub.emit(json!({"type": "claude_login"}));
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

    fn none() -> std::collections::HashMap<String, String> {
        std::collections::HashMap::new()
    }

    #[test]
    fn only_the_admin_manages_people_and_sees_the_claude_login() {
        assert_eq!(
            call("people", "list", &json!({}), false, &none())
                .unwrap()
                .0,
            "people"
        );
        for (kind, action, args) in [
            ("people", "add", json!({"name": "mira"})),
            ("people", "instances", json!({})),
            ("people", "remove", json!({"plan": "{}"})),
            ("projects", "list", json!({"instance": "ana"})),
            (
                "projects",
                "create",
                json!({"instance": "ana", "from": {"new": "x"}}),
            ),
            ("claude_login", "", json!({})),
        ] {
            let error = call(kind, action, &args, false, &none()).unwrap_err();
            assert_eq!(
                wire::Refusal::parse(&error.to_string()).map(|(reason, _)| reason),
                Some(wire::Refusal::AdminOnly),
                "{kind} {action}"
            );
            assert!(
                call(kind, action, &args, true, &none()).is_ok(),
                "{kind} {action}"
            );
        }
        // A person's own container projects need no admin.
        let (method, args) = call(
            "projects",
            "create",
            &json!({"from": {"new": "soup"}}),
            false,
            &none(),
        )
        .unwrap();
        assert_eq!(method, "container_project_create");
        assert_eq!(args, json!({"from": {"new": "soup"}}));
    }

    #[test]
    fn a_chat_share_names_its_conversation_and_never_a_received_one() {
        let own = "muxscope:machine:v1/9:groceries/8:conv-key".to_owned();
        let peer = muxscope_protocol::peer_key(
            "ana",
            &muxscope_protocol::machine_key("recipes", "muxscope:conversation:v1/6:claude/2:c1")
                .unwrap(),
        )
        .unwrap();
        let chats: std::collections::HashMap<String, String> =
            [(own.clone(), "t1".to_owned()), (peer, "t2".to_owned())].into();
        let (method, args) = call(
            "shares",
            "share",
            &json!({"kind": "chat", "topic": "t1", "person": "ana", "role": "viewer"}),
            false,
            &chats,
        )
        .unwrap();
        assert_eq!(method, "share");
        assert_eq!(
            args,
            json!({"kind": "chat", "conversation_key": own, "person": "ana", "role": "viewer"})
        );
        let error = call(
            "shares",
            "share",
            &json!({"kind": "chat", "topic": "t2", "person": "carol", "role": "viewer"}),
            false,
            &chats,
        )
        .unwrap_err();
        assert!(error.to_string().starts_with("share_none:"), "{error}");
    }

    #[test]
    fn plans_travel_as_opaque_text() {
        let (method, args) = call(
            "people",
            "remove",
            &json!({"plan": "{\"name\":\"ana\",\"hash\":\"x\"}"}),
            true,
            &none(),
        )
        .unwrap();
        assert_eq!(method, "instance_remove");
        assert_eq!(args, json!({"plan": {"name": "ana", "hash": "x"}}));
        assert!(
            call(
                "people",
                "remove",
                &json!({"plan": "not json"}),
                true,
                &none()
            )
            .is_err()
        );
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
}
