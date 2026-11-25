//! Calls about what other people share, routed to their workers; listings
//! merged with this worker's own; and this person's people and shares.
//! Only the worker routes: it holds the links. A call the worker makes while
//! serving another (`Control`'s depth) stays local.
//!
//! What a share allows is checked here before anything is sent, and again
//! by the sharer's worker, which decides. What comes back is untrusted: every key is
//! wrapped with the link's own person.

use super::{
    Peers,
    link::{self, Link, State},
    serve,
    shares::{self, Share},
};
use crate::control::methods::Control;
use crate::people::remote::{Bounds, Wrapping, text};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use vendetta_protocol::{Event, machine_identity, peer_identity, peer_key};

/// What a handle for another person's agent or conversation names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub person: String,
    /// The person's own key: a process key for a live agent, the
    /// conversation key for a history entry.
    pub key: String,
    pub history: bool,
}

impl crate::people::remote::Target for Target {
    const PREFIX: &'static str = "peer";
}

/// Each connection's handles for other people's agents and entries.
pub type Handles = crate::people::remote::Handles<Target>;

/// How a person's worker's answers are made safe to hand on.
const WRAPPING: Wrapping = Wrapping {
    key: peer_key,
    marker: "peer",
    removed: &["image_refs", "local_root", "cwd", "share", "shares"],
    emptied: &[],
};

/// Makes what a person's worker returned safe to hand on: every key wrapped
/// with their name (one that cannot be is dropped), their paths removed, and
/// final references marked as theirs.
pub fn wrap(person: &str, value: &mut Value) {
    WRAPPING.wrap(person, value);
}

/// How long a forwarded method may take: waits and launches long, the rest short.
const BOUNDS: Bounds = Bounds {
    wait_max: 30,
    slow: &["create_agent", "resume_agent"],
    long: Duration::from_secs(200),
    short: Duration::from_secs(70),
};

fn timeout(method: &str, args: &Value) -> Duration {
    BOUNDS.timeout(method, args)
}

/// Whether any key in `fields` of `args` names another person's agent.
fn names_peer(args: &Value, fields: &[&str]) -> bool {
    crate::people::remote::keys_in(args, fields)
        .into_iter()
        .any(|key| peer_identity(key).is_some())
}

/// Routes one call, or `None` for the rest of the worker to answer.
pub fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    match name {
        "people" => return people().map(Some),
        "shares" => return list_shares().map(Some),
        "share" => return share(args).map(Some),
        "unshare" => return unshare(args).map(Some),
        "leave_share" => return leave(args).map(Some),
        "proxy_target" => return proxy_target(args).map(Some),
        "list_agents" => return listing(control, name, args, "agents", false).map(Some),
        "list_history" => return listing(control, name, args, "entries", true).map(Some),
        "overview" => return overview(control, args).map(Some),
        "teams" => return teams(control, args).map(Some),
        "chat_people" | "person_notes" | "add_person_note" => {
            return person_notes(control, name, args).map(Some);
        }
        _ => {}
    }
    let Some(peers) = super::peers() else {
        return Ok(None);
    };
    match name {
        "read_final" => {
            let Some((person, args)) = WRAPPING.final_reference(args) else {
                return Ok(None);
            };
            let link = link_of(&peers, &person)?;
            let mut result = link.call(&peers, "read_final", args, timeout(name, &Value::Null))?;
            wrap(&person, &mut result);
            Ok(Some(result))
        }
        "create_agent" if args["person"].is_string() => create(control, &peers, args).map(Some),
        "agent_info" | "agent_commands" if args.get("id").is_none() => {
            let Some((person, inner)) = args["conversation_key"].as_str().and_then(peer_identity)
            else {
                return Ok(None);
            };
            check_shared(&peers, person, &[inner], name)?;
            let link = link_of(&peers, person)?;
            let mut result = link.call(
                &peers,
                name,
                json!({"conversation_key": inner}),
                timeout(name, args),
            )?;
            wrap(person, &mut result);
            Ok(Some(result))
        }
        "mute_agents" if names_peer(args, &["agents"]) => mute(control, args).map(Some),
        "team" | "assign_agents" | "release_agents" | "set_managers" | "delete_agent"
        | "set_team_choice" | "keep_agents" | "rename_agent" | "set_agent_choice"
            if names_peer(
                args,
                &[
                    "manager",
                    "managers",
                    "members",
                    "agents",
                    "agent",
                    "conversation_key",
                ],
            ) =>
        {
            bail!("peer_unsupported: {name} is for your own agents, not ones shared with you")
        }
        "create_schedule" | "update_schedule" if names_peer(args, &["reuse_from"]) => {
            bail!("peer_unsupported: schedules stay with their owner's agents")
        }
        _ => {
            let Some(target) = args["id"]
                .as_str()
                .and_then(|id| control.peer_handles().get(id).cloned())
            else {
                return Ok(None);
            };
            forward(control, &peers, &target, name, args).map(Some)
        }
    }
}

/// Notes between the people of a shared chat: this worker's own chats here,
/// others' at their sharer's worker. Only a supervised plugin (messaging) asks:
/// agents never see these notes.
fn person_notes(control: &mut Control, method: &str, args: &Value) -> Result<Value> {
    ensure!(
        control.supervised_caller(),
        "{method} is for Vendetta's apps, not agents"
    );
    let key = text(args, "conversation_key");
    ensure!(!key.is_empty(), "Missing conversation_key");
    let Some((person, inner)) = peer_identity(key) else {
        let me = super::peers()
            .map(|peers| peers.directory().me.name)
            .context("not_shared: only a shared chat has notes between people")?;
        return match method {
            "chat_people" => super::notes::people(key),
            "person_notes" => super::notes::list(key),
            _ => super::notes::add(key, &me, args),
        };
    };
    let peers = super::peers().context("share_none: this is not shared with you, or no longer")?;
    ensure!(
        listed(&peers, person, &[inner]),
        "share_none: this is not shared with you, or no longer"
    );
    let link = link_of(&peers, person)?;
    let mut forwarded = json!({"conversation_key": inner});
    if method == "add_person_note" {
        forwarded["text"] = args["text"].clone();
        forwarded["mentions"] = args["mentions"].clone();
    }
    link.call(&peers, method, forwarded, timeout(method, args))
}

fn link_of(peers: &Peers, person: &str) -> Result<Arc<Link>> {
    let link = peers
        .links
        .get(person)
        .with_context(|| format!("share_none: nobody called {person}"))?;
    ensure!(
        link.state() == State::Linked,
        "peer_unreachable: {}'s Vendetta cannot be reached right now",
        link.snapshot().by
    );
    Ok(link)
}

/// Whether the person's last listing shows a conversation, by its keys.
fn listed(peers: &Peers, person: &str, keys: &[&str]) -> bool {
    let Some(link) = peers.links.get(person) else {
        return false;
    };
    let snapshot = link.snapshot();
    snapshot
        .agents
        .iter()
        .chain(&snapshot.history)
        .any(|entry| {
            keys.iter().any(|key| {
                text(entry, "process_key") == *key || text(entry, "conversation_key") == *key
            })
        })
}

/// Refuses, sending nothing, what is not shared or not offered across a share.
fn check_shared(peers: &Peers, person: &str, keys: &[&str], method: &str) -> Result<()> {
    ensure!(
        listed(peers, person, keys),
        "share_none: this is not shared with you, or no longer"
    );
    ensure!(
        serve::allowed(method),
        "peer_unsupported: {method} is not offered across a share"
    );
    Ok(())
}

/// What of this person's sent a prompt, as the sharer's worker shows it.
fn via(control: &mut Control, args: &Value) -> Result<Value> {
    let claimed = args
        .get("origin")
        .filter(|origin| !origin.is_null())
        .cloned();
    let origin: crate::agents::prompts::Origin =
        serde_json::from_value(control.origin_for_machine(claimed)?)?;
    use crate::agents::prompts::OriginKind;
    Ok(match origin.kind {
        OriginKind::Agent => json!({"kind": "agent", "name": origin.name}),
        OriginKind::Schedule => json!({"kind": "schedule"}),
        OriginKind::Dictation => json!({"kind": "dictation"}),
        _ if control.supervised_caller() => json!({"kind": "app"}),
        _ => json!({"kind": "terminal"}),
    })
}

fn forward(
    control: &mut Control,
    peers: &Peers,
    target: &Target,
    method: &str,
    args: &Value,
) -> Result<Value> {
    check_shared(peers, &target.person, &[&target.key], method)?;
    ensure!(
        !target.history || method == "resume_agent" || method == "agent_info",
        "Unknown agent handle; call list_agents first"
    );
    let link = link_of(peers, &target.person)?;
    let mut forwarded = args.clone();
    if matches!(method, "send_message" | "send_image") {
        forwarded["via"] = via(control, args)?;
        if let Some(map) = forwarded.as_object_mut() {
            map.remove("origin");
        }
    }
    let host_id = args["id"].clone();
    let mut result = link.with(peers, |client| {
        forwarded["id"] = json!(link::handle(client, &target.key, target.history)?);
        client.call_timeout(method, forwarded.clone(), timeout(method, &forwarded))
    })?;
    wrap(&target.person, &mut result);
    crate::people::remote::restore_id(&mut result, host_id);
    if matches!(
        method,
        "send_message" | "send_image" | "resume_agent" | "interrupt_agent"
    ) {
        link.wake_now();
    }
    Ok(result)
}

fn create(control: &mut Control, peers: &Peers, args: &Value) -> Result<Value> {
    let person = text(args, "person");
    let project = text(args, "project");
    let link = link_of(peers, person)?;
    let shared = link
        .snapshot()
        .shares
        .iter()
        .any(|share| share["project"] == project);
    ensure!(shared, "share_none: {project} is not shared with you");
    let mut forwarded = json!({"project": project});
    for field in ["provider", "name", "model", "effort"] {
        if let Some(value) = args.get(field).filter(|value| value.is_string()) {
            forwarded[field] = value.clone();
        }
    }
    let _ = control;
    let mut receipt = link.call(
        peers,
        "create_agent",
        forwarded,
        timeout("create_agent", args),
    )?;
    wrap(person, &mut receipt);
    receipt["shared"] = json!({"person": person});
    link.wake_now();
    Ok(receipt)
}

/// A received agent or conversation, as this worker lists it.
fn peer_entry(
    control: &mut Control,
    person: &str,
    by: &str,
    state: State,
    mut entry: Value,
    history: bool,
) -> Option<Value> {
    let process = text(&entry, "process_key").to_owned();
    let conversation = text(&entry, "conversation_key").to_owned();
    machine_identity(&conversation)?;
    entry["share"]["id"].as_str()?;
    wrap(person, &mut entry);
    let key = if history {
        conversation.clone()
    } else {
        process.clone()
    };
    if key.is_empty() {
        return None;
    }
    entry["id"] = json!(control.peer_handle(Target {
        person: person.to_owned(),
        key,
        history,
    }));
    entry["pid"] = json!(0);
    for field in ["pane", "window", "window_name", "tmux_session_id"] {
        if entry.get(field).is_some() {
            entry[field] = json!("");
        }
    }
    if !history {
        entry["pane_index"] = json!(0);
        entry["window_index"] = json!(0);
        entry["sessions"] = json!([]);
    }
    if let Some(machine) = entry.get_mut("machine").and_then(Value::as_object_mut) {
        machine.insert("host_pane".into(), Value::Null);
    }
    let mutes = crate::agents::mutes::current();
    let muted = crate::agents::mutes::muted(
        &mutes,
        text(&entry, "conversation_key"),
        text(&entry, "process_key"),
    );
    entry["muted"] = json!(muted);
    entry["kept"] = json!(false);
    entry["manager"] = json!(entry["manager"].as_bool().unwrap_or(false));
    if let Some(map) = entry.as_object_mut() {
        map.remove("deletes_ms");
        map.remove("declared");
    }
    entry["shared"] = json!({"by": by, "person": person, "key": conversation, "state": match state {
        State::Linked => "linked",
        _ => "unreachable",
    }});
    Some(entry)
}

/// Annotates this person's own entries with who sees them.
fn annotate_given(entries: &mut [Value]) {
    let given = shares::current();
    if given.shares.is_empty() {
        return;
    }
    let directory = super::peers().map(|peers| peers.directory());
    for entry in entries {
        let keys: Vec<String> = ["conversation_key", "process_key"]
            .iter()
            .map(|field| text(entry, field).to_owned())
            .filter(|key| !key.is_empty())
            .collect();
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let list: Vec<Value> = given
            .given(&refs)
            .into_iter()
            .map(|share| {
                let name = directory
                    .as_ref()
                    .and_then(|directory| directory.display_name(&share.person))
                    .unwrap_or(&share.person);
                json!({"id": share.id, "person": share.person, "name": name})
            })
            .collect();
        if !list.is_empty() {
            entry["shares"] = json!(list);
        }
    }
}

fn listing(
    control: &mut Control,
    name: &str,
    args: &Value,
    list: &str,
    history: bool,
) -> Result<Value> {
    let mut listing = control.call_local(name, args.clone())?;
    if let Some(entries) = listing[list].as_array_mut() {
        annotate_given(entries);
    }
    let mut added = shared_entries(control, history);
    if let Some(key) = args["conversation_key"].as_str() {
        added.retain(|entry| entry["conversation_key"] == key);
    }
    crate::people::remote::extend(&mut listing, list, added);
    Ok(listing)
}

/// What other people share with this person, as listings show it: live
/// agents, or with `history` their conversations.
pub(crate) fn shared_entries(control: &mut Control, history: bool) -> Vec<Value> {
    let Some(peers) = super::peers() else {
        return Vec::new();
    };
    let mut added = Vec::new();
    for link in peers.links.all() {
        let state = link.state();
        let person = link.name();
        let snapshot = link.snapshot();
        let entries = if history {
            snapshot.history
        } else if state == State::Linked {
            snapshot.agents
        } else {
            // Unreachable: its agents keep their last state, refusing writes.
            snapshot.agents
        };
        for entry in entries {
            if let Some(entry) = peer_entry(control, &person, &snapshot.by, state, entry, history) {
                added.push(entry);
            }
        }
    }
    added
}

/// This person's teams, then the teams of what others share with them, keys
/// wrapped as their listings' are.
fn teams(control: &mut Control, args: &Value) -> Result<Value> {
    let mut listing = control.call_local("teams", args.clone())?;
    if let Some(peers) = super::peers() {
        for link in peers.links.all() {
            merge_teams(&mut listing, &link.name(), &link.snapshot().teams);
        }
    }
    Ok(listing)
}

/// Adds a person's `teams` answer to `listing`: only their machines' keys,
/// each wrapped with their name; a team or member left with none is dropped.
fn merge_teams(listing: &mut Value, person: &str, theirs: &Value) {
    let wrapped = |key: &Value| {
        key.as_str()
            .filter(|key| machine_identity(key).is_some())
            .and_then(|key| peer_key(person, key))
    };
    let keys = |list: &Value| -> Vec<String> {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(wrapped)
            .collect()
    };
    let added: Vec<Value> = theirs["teams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|team| {
            let manager = wrapped(&team["manager"])?;
            Some(json!({"manager": manager, "members": keys(&team["members"])}))
        })
        .collect();
    if let Some(ours) = listing["teams"].as_array_mut() {
        ours.extend(added);
    }
    let Some(ours) = listing["managers"].as_object_mut() else {
        return;
    };
    for (member, managers) in theirs["managers"].as_object().into_iter().flatten() {
        let (Some(member), managers) = (wrapped(&json!(member)), keys(managers)) else {
            continue;
        };
        if !managers.is_empty() {
            ours.insert(member, json!(managers));
        }
    }
}

fn overview(control: &mut Control, args: &Value) -> Result<Value> {
    let mut board = control.call_local("overview", args.clone())?;
    for section in crate::people::remote::SECTIONS {
        if let Some(entries) = board[section].as_array_mut() {
            annotate_given(entries);
        }
    }
    let Some(peers) = super::peers() else {
        return Ok(board);
    };
    for link in peers.links.all() {
        let state = link.state();
        if state != State::Linked {
            continue;
        }
        let person = link.name();
        let snapshot = link.snapshot();
        let Some(theirs) = snapshot.overview else {
            continue;
        };
        for section in crate::people::remote::SECTIONS {
            for entry in theirs[section].as_array().cloned().unwrap_or_default() {
                let history = section == "ended";
                if let Some(entry) =
                    peer_entry(control, &person, &snapshot.by, state, entry, history)
                    && let Some(list) = board[section].as_array_mut()
                {
                    list.push(entry);
                }
            }
        }
    }
    crate::people::remote::sort_overview(&mut board);
    Ok(board)
}

/// Mutes of shared agents are this person's own: they silence only this
/// person's alerts.
fn mute(control: &mut Control, args: &Value) -> Result<Value> {
    let keys: Vec<String> = args["agents"]
        .as_array()
        .context("mute_agents takes agents")?
        .iter()
        .filter_map(|key| key.as_str().map(str::to_owned))
        .collect();
    ensure!(
        keys.iter().all(|key| peer_identity(key).is_some()),
        "peer_unsupported: mute your own and shared agents in separate calls"
    );
    let muted = args["muted"].as_bool().context("mute_agents takes muted")?;
    let listed = listing(control, "list_agents", &json!({}), "agents", false)?;
    let history = listing(
        control,
        "list_history",
        &json!({"limit": 2000}),
        "entries",
        true,
    )?;
    let known = |key: &str| {
        listed["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(history["entries"].as_array().into_iter().flatten())
            .any(|entry| {
                text(entry, "conversation_key") == key || text(entry, "process_key") == key
            })
    };
    ensure!(
        keys.iter().all(|key| known(key)),
        "Unknown agent key; list_agents first"
    );
    crate::agents::mutes::update(|mutes| crate::agents::mutes::set(mutes, &keys, muted))?;
    if let Some(peers) = super::peers() {
        (peers.context.publish)(&Event::Agents);
        (peers.context.publish)(&Event::History);
    }
    Ok(json!({"agents": keys, "muted": muted}))
}

fn people() -> Result<Value> {
    let Some(peers) = super::peers() else {
        let name = super::identity::own_name();
        return Ok(
            json!({"me": {"name": name, "display_name": name, "admin": false},
            "people": []}),
        );
    };
    let directory = peers.directory();
    let people: Vec<Value> = directory
        .people
        .iter()
        .map(|person| {
            let state = peers
                .links
                .get(&person.name)
                .map_or(State::Unreachable, |link| link.state());
            json!({"name": person.name, "display_name": person.display_name,
                "admin": person.admin, "state": state})
        })
        .collect();
    Ok(
        json!({"me": {"name": directory.me.name, "display_name": directory.me.display_name,
        "admin": directory.me.admin}, "people": people}),
    )
}

fn given_json(share: &Share) -> Value {
    let name = super::peers()
        .and_then(|peers| {
            peers
                .directory()
                .display_name(&share.person)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| share.person.clone());
    json!({"id": share.id, "project": share.project, "person": share.person, "name": name,
        "created_ms": share.created_ms})
}

pub(crate) fn list_shares() -> Result<Value> {
    let given: Vec<Value> = shares::current().shares.iter().map(given_json).collect();
    let mut received = Vec::new();
    if let Some(peers) = super::peers() {
        for link in peers.links.all() {
            let person = link.name();
            let snapshot = link.snapshot();
            let state = match link.state() {
                State::Linked => "linked",
                _ => "unreachable",
            };
            for share in &snapshot.shares {
                received.push(json!({"id": share["id"], "project": share["project"],
                    "by": snapshot.by, "person": person, "state": state}));
            }
        }
    }
    Ok(json!({"given": given, "received": received}))
}

fn published() {
    if let Some(peers) = super::peers() {
        for event in [Event::Shares, Event::Agents, Event::History] {
            (peers.context.publish)(&event);
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareArgs {
    project: String,
    person: String,
}

/// Chats is never shared, whatever its case.
fn refuses_share(project: &str) -> bool {
    project.eq_ignore_ascii_case(vendetta_protocol::CHATS)
}

fn share(args: &Value) -> Result<Value> {
    let args: ShareArgs = serde_json::from_value(args.clone())?;
    let peers = super::peers().context("peer_unsupported: this worker has no people")?;
    let directory = peers.directory();
    ensure!(
        args.person != directory.me.name,
        "share_none: you cannot share with yourself"
    );
    ensure!(
        directory.by_name(&args.person).is_some(),
        "share_none: nobody called {}",
        args.person
    );
    let project = args.project.clone();
    // Chats, with the Master in it, is the person's own: it goes to nobody else.
    ensure!(
        !refuses_share(&project),
        "share_none: {project} is your Chats, which is not shared"
    );
    ensure!(
        crate::people::machines::link::links().is_some_and(|links| links.get(&project).is_some()),
        "not_container: {project} is not a container project"
    );
    let share = shares::update(|store| {
        store.add(Share {
            id: shares::new_id()?,
            project,
            person: args.person.clone(),
            created_ms: chrono::Utc::now().timestamp_millis(),
        })
    })?;
    published();
    Ok(json!({ "share": given_json(&share) }))
}

fn unshare(args: &Value) -> Result<Value> {
    let id = text(args, "id").to_owned();
    let removed = shares::update(|store| Ok(store.retain(|share| share.id != id)))?;
    ensure!(removed, "share_none: no such share");
    published();
    Ok(json!({ "unshared": id }))
}

/// Leaves a share another person gave: their worker removes it.
/// An instance's machine asks the admin's proxies for its folders.
fn proxy_target(args: &Value) -> Result<Value> {
    let peers = super::peers().context("proxy_unavailable: this worker links to no admin")?;
    let admin = peers
        .links
        .all()
        .into_iter()
        .find(|link| link.person.lock().unwrap().admin)
        .context("proxy_unavailable: this worker links to no admin")?;
    let link = link_of(&peers, &admin.name())?;
    link.call(
        &peers,
        "proxy_target",
        json!({ "machine": text(args, "machine") }),
        timeout("", &Value::Null),
    )
}

fn leave(args: &Value) -> Result<Value> {
    let id = text(args, "id");
    let peers = super::peers().context("share_none: no such share")?;
    let link = peers
        .links
        .all()
        .into_iter()
        .find(|link| link.snapshot().shares.iter().any(|share| share["id"] == id))
        .context("share_none: no share with that id was given to you")?;
    let name = link.name();
    let link = link_of(&peers, &name)?;
    let result = link.call(
        &peers,
        "leave_share",
        json!({ "id": id }),
        timeout("", &Value::Null),
    )?;
    link.wake_now();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chats_is_never_shared() {
        for project in ["chats", "Chats", vendetta_protocol::CHATS] {
            assert!(refuses_share(project), "{project}");
        }
        assert!(!refuses_share("groceries"));
    }

    fn conversation(session: &str) -> String {
        let inner = vendetta_protocol::serialized_key("conversation", &["claude", session]);
        vendetta_protocol::machine_key("groceries", &inner).unwrap()
    }

    #[test]
    fn what_a_person_returns_names_only_their_own() {
        let mine = conversation("a");
        let mut value = json!({"conversation_key": mine, "managers": ["not a key"],
            "cwd": "/home/georgi/x", "image_refs": ["/x.png"],
            "members": [mine, "junk"],
            "final_reference": {"record_id": "r", "digest": "d", "inode": 1, "machine": "groceries"}});
        wrap("georgi", &mut value);
        assert_eq!(
            peer_identity(value["conversation_key"].as_str().unwrap()),
            Some(("georgi", mine.as_str()))
        );
        assert_eq!(value["managers"], json!([]));
        assert!(value.get("cwd").is_none());
        assert!(value.get("image_refs").is_none());
        assert_eq!(value["members"].as_array().unwrap().len(), 1);
        assert_eq!(value["final_reference"]["peer"], "georgi");
    }

    #[test]
    fn shared_teams_are_merged_with_their_keys_wrapped() {
        let (lead, member) = (conversation("a"), conversation("b"));
        let host = vendetta_protocol::serialized_key("conversation", &["claude", "m"]);
        let mut listing = json!({"teams": [{"manager": host, "members": [], "choices": {}}],
            "managers": {}});
        let theirs = json!({
            "teams": [{"manager": lead, "members": [member, host]}, {"manager": host, "members": [lead]}],
            "managers": {member.clone(): [lead, host], host.clone(): [lead]},
        });
        merge_teams(&mut listing, "georgi", &theirs);
        let (lead, member) = (
            peer_key("georgi", &lead).unwrap(),
            peer_key("georgi", &member).unwrap(),
        );
        assert_eq!(
            listing,
            json!({"teams": [{"manager": host, "members": [], "choices": {}},
                    {"manager": lead, "members": [member]}],
                "managers": {member: [lead]}})
        );
        let before = listing.clone();
        merge_teams(&mut listing, "georgi", &Value::Null);
        assert_eq!(listing, before, "no teams read yet adds nothing");
    }

    #[test]
    fn calls_that_name_shared_agents_are_found() {
        let key = peer_key("georgi", &conversation("a")).unwrap();
        assert!(names_peer(&json!({"agents": [key]}), &["agents"]));
        assert!(names_peer(&json!({"manager": key}), &["manager"]));
        assert!(!names_peer(
            &json!({"agents": [conversation("a")]}),
            &["agents"]
        ));
    }
}
