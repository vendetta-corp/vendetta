//! Calls about what other people share, routed to their workers; listings
//! merged with this worker's own; and this person's people and shares.
//! Only the worker routes: it holds the links. A call the worker makes while
//! serving another (`Control`'s depth) stays local.
//!
//! The role is checked here before anything is sent, and again by the
//! sharer's worker, which decides. What comes back is untrusted: every key is
//! wrapped with the link's own person.

use super::{
    Peers,
    link::{self, Link, State},
    serve,
    shares::{self, Share},
};
use crate::mcp_control::Control;
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::{Event, ShareKind, ShareRole, machine_identity, peer_identity, peer_key};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};

/// What a handle for another person's agent or conversation names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub person: String,
    /// The person's own key: a process key for a live agent, the
    /// conversation key for a history entry.
    pub key: String,
    pub history: bool,
}

const MAX_HANDLES: usize = 8192;

/// Each connection's handles for other people's agents and entries.
#[derive(Default)]
pub struct Handles {
    by_id: HashMap<String, Target>,
    by_target: HashMap<Target, String>,
    next: u64,
}

impl Handles {
    pub fn handle(&mut self, namespace: &str, target: Target) -> String {
        if let Some(id) = self.by_target.get(&target) {
            return id.clone();
        }
        if self.by_id.len() >= MAX_HANDLES {
            self.by_id.clear();
            self.by_target.clear();
        }
        self.next += 1;
        let id = format!("peer-{namespace}-{}", self.next);
        self.by_id.insert(id.clone(), target.clone());
        self.by_target.insert(target, id.clone());
        id
    }

    pub fn get(&self, id: &str) -> Option<&Target> {
        self.by_id.get(id)
    }
}

/// Fields that hold keys in what a person's worker returns.
const KEY_FIELDS: [&str; 6] = [
    "process_key",
    "conversation_key",
    "managed_by",
    "manager",
    "previous",
    "current",
];

/// Makes what a person's worker returned safe to hand on: every key wrapped
/// with their name (one that cannot be is dropped), their paths removed, and
/// final references marked as theirs.
pub fn wrap(person: &str, value: &mut Value) {
    match value {
        Value::Object(map) => {
            for field in ["image_refs", "local_root", "cwd", "share", "shares"] {
                map.remove(field);
            }
            for (field, item) in map.iter_mut() {
                match item {
                    Value::String(key) if KEY_FIELDS.contains(&field.as_str()) => {
                        *item = peer_key(person, key).map_or(Value::Null, Value::String);
                    }
                    Value::Array(keys) if field == "members" || field == "agents" => {
                        keys.retain_mut(|key| match key {
                            Value::String(text) => match peer_key(person, text) {
                                Some(wrapped) => {
                                    *text = wrapped;
                                    true
                                }
                                None => false,
                            },
                            other => {
                                wrap(person, other);
                                true
                            }
                        });
                    }
                    other => wrap(person, other),
                }
            }
            if map.contains_key("record_id")
                && map.contains_key("digest")
                && map.contains_key("inode")
            {
                map.insert("peer".into(), json!(person));
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| wrap(person, item)),
        _ => {}
    }
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

fn timeout(method: &str, args: &Value) -> Duration {
    match method {
        "wait_for_agent" => {
            Duration::from_secs(args["timeout_seconds"].as_u64().unwrap_or(10).clamp(1, 600) + 30)
        }
        "create_agent" | "resume_agent" => Duration::from_secs(200),
        _ => Duration::from_secs(70),
    }
}

/// Whether any key in `fields` of `args` names another person's agent.
fn names_peer(args: &Value, fields: &[&str]) -> bool {
    fields.iter().any(|field| match &args[*field] {
        Value::String(key) => peer_identity(key).is_some(),
        Value::Array(keys) => keys
            .iter()
            .any(|key| key.as_str().and_then(peer_identity).is_some()),
        _ => false,
    })
}

/// Routes one call, or `None` for the rest of the worker to answer.
pub fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    match name {
        "people" => return people().map(Some),
        "shares" => return list_shares().map(Some),
        "share" => return share(args).map(Some),
        "set_share_role" => return set_role(args).map(Some),
        "unshare" => return unshare(args).map(Some),
        "leave_share" => return leave(args).map(Some),
        "list_agents" => return listing(control, name, args, "agents", false).map(Some),
        "list_history" => return listing(control, name, args, "entries", true).map(Some),
        "overview" => return overview(control, args).map(Some),
        _ => {}
    }
    let Some(peers) = super::peers() else {
        return Ok(None);
    };
    match name {
        "read_final" => {
            let Some(person) = args["reference"]["peer"].as_str() else {
                return Ok(None);
            };
            let mut args = args.clone();
            if let Some(reference) = args["reference"].as_object_mut() {
                reference.remove("peer");
            }
            let link = link_of(&peers, person)?;
            let mut result = link.call(&peers, "read_final", args, timeout(name, &Value::Null))?;
            wrap(person, &mut result);
            Ok(Some(result))
        }
        "create_agent" if args["person"].is_string() => create(control, &peers, args).map(Some),
        "agent_info" | "agent_commands" if args.get("id").is_none() => {
            let Some((person, inner)) = args["conversation_key"].as_str().and_then(peer_identity)
            else {
                return Ok(None);
            };
            check_role(&peers, person, &[inner], name)?;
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
        "team" | "assign_agents" | "release_agents" | "delete_member" | "set_team_choice"
        | "keep_agents" | "rename_agent"
            if names_peer(
                args,
                &["manager", "members", "agents", "agent", "conversation_key"],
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

fn link_of(peers: &Peers, person: &str) -> Result<Arc<Link>> {
    let link = peers
        .links
        .get(person)
        .with_context(|| format!("share_none: nobody called {person}"))?;
    ensure!(
        link.state() == State::Linked,
        "peer_unreachable: {}'s Muxscope cannot be reached right now",
        link.snapshot().by
    );
    Ok(link)
}

/// The role the person's last listing gave a conversation, by its keys.
fn role_of(peers: &Peers, person: &str, keys: &[&str]) -> Option<ShareRole> {
    let snapshot = peers.links.get(person)?.snapshot();
    snapshot
        .agents
        .iter()
        .chain(&snapshot.history)
        .find(|entry| {
            keys.iter().any(|key| {
                text(entry, "process_key") == *key || text(entry, "conversation_key") == *key
            })
        })
        .and_then(|entry| serde_json::from_value(entry["share"]["role"].clone()).ok())
}

/// Refuses, sending nothing, what the share's role does not allow.
fn check_role(peers: &Peers, person: &str, keys: &[&str], method: &str) -> Result<()> {
    let role = role_of(peers, person, keys)
        .context("share_none: this is not shared with you, or no longer")?;
    match serve::allowed(method, role) {
        Some(true) => Ok(()),
        Some(false) => bail!("share_role: a viewer cannot {method}"),
        None => bail!("peer_unsupported: {method} is not offered across a share"),
    }
}

/// What of this person's sent a prompt, as the sharer's worker shows it.
fn via(control: &mut Control, args: &Value) -> Result<Value> {
    let claimed = args
        .get("origin")
        .filter(|origin| !origin.is_null())
        .cloned();
    let origin: crate::prompts::Origin =
        serde_json::from_value(control.origin_for_machine(claimed)?)?;
    use crate::prompts::OriginKind;
    Ok(match origin.kind {
        OriginKind::Agent => json!({"kind": "agent", "name": origin.name}),
        OriginKind::Schedule => json!({"kind": "schedule"}),
        OriginKind::Dictation => json!({"kind": "dictation"}),
        _ if control.supervised_caller() => json!({"kind": "app"}),
        _ => json!({"kind": "chooser"}),
    })
}

fn forward(
    control: &mut Control,
    peers: &Peers,
    target: &Target,
    method: &str,
    args: &Value,
) -> Result<Value> {
    check_role(peers, &target.person, &[&target.key], method)?;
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
    if result.get("id").is_some() {
        result["id"] = host_id;
    }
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
    let shared = link.snapshot().shares.iter().any(|share| {
        share["kind"] == "project" && share["project"] == project && share["role"] == "collaborator"
    });
    ensure!(
        shared,
        "share_role: {project} is not shared with you as a collaborator"
    );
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
    let share = entry["share"].clone();
    let role: ShareRole = serde_json::from_value(share["role"].clone()).ok()?;
    let kind: ShareKind = serde_json::from_value(share["kind"].clone()).ok()?;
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
    let mutes = crate::mutes::current();
    let muted = crate::mutes::muted(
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
    entry["shared"] = json!({"by": by, "person": person, "role": role, "kind": kind,
    "key": conversation, "state": match state {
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
                json!({"id": share.id, "person": share.person, "name": name,
                    "role": share.role, "kind": share.kind})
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
    let added = shared_entries(control, history);
    if let Some(entries) = listing[list].as_array_mut() {
        entries.extend(added);
    }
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
        if state == State::Squatted {
            continue;
        }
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

fn overview(control: &mut Control, args: &Value) -> Result<Value> {
    let mut board = control.call_local("overview", args.clone())?;
    for section in ["attention", "running", "ready", "ended"] {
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
        for section in ["attention", "running", "ready", "ended"] {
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
    shared_projects(&mut board);
    let by = |entry: &Value| entry["updated_ms"].as_i64().unwrap_or_default();
    if let Some(list) = board["attention"].as_array_mut() {
        list.sort_by_key(by);
    }
    for section in ["running", "ready", "ended"] {
        if let Some(list) = board[section].as_array_mut() {
            list.sort_by_key(|entry| std::cmp::Reverse(by(entry)));
        }
    }
    Ok(board)
}

/// Adds each shared project with live agents to the overview's `projects`,
/// counted as the worker counts its own, with `person` and `shared_by`: a
/// person's project is apart from a same-named one of this person's.
fn shared_projects(board: &mut Value) {
    let mut counts: std::collections::BTreeMap<(String, String), (String, [u64; 3])> =
        std::collections::BTreeMap::new();
    for (slot, section) in ["attention", "running", "ready"].into_iter().enumerate() {
        for entry in board[section].as_array().into_iter().flatten() {
            let shared = &entry["shared"];
            let (Some(person), Some(project)) =
                (shared["person"].as_str(), entry["project"].as_str())
            else {
                continue;
            };
            let by = shared["by"].as_str().unwrap_or(person);
            counts
                .entry((person.to_owned(), project.to_owned()))
                .or_insert_with(|| (by.to_owned(), [0; 3]))
                .1[slot] += 1;
        }
    }
    let Some(projects) = board["projects"].as_array_mut() else {
        return;
    };
    for ((person, name), (by, [attention, running, ready])) in counts {
        projects.push(
            json!({"name": name, "attention": attention, "running": running,
            "ready": ready, "person": person, "shared_by": by}),
        );
    }
    let count = |project: &Value, field: &str| project[field].as_u64().unwrap_or_default();
    projects.sort_by(|a, b| {
        count(b, "attention")
            .cmp(&count(a, "attention"))
            .then(count(b, "running").cmp(&count(a, "running")))
            .then(text(a, "name").cmp(text(b, "name")))
            .then(text(a, "person").cmp(text(b, "person")))
    });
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
    crate::mutes::update(|mutes| crate::mutes::set(mutes, &keys, muted))?;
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
    json!({"id": share.id, "kind": share.kind, "project": share.project,
        "conversation_key": share.conversation_key, "person": share.person, "name": name,
        "role": share.role, "created_ms": share.created_ms})
}

fn list_shares() -> Result<Value> {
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
                let conversation_key = share["conversation_key"]
                    .as_str()
                    .and_then(|key| peer_key(&person, key));
                received.push(json!({"id": share["id"], "kind": share["kind"],
                    "project": share["project"], "conversation_key": conversation_key,
                    "by": snapshot.by, "person": person, "role": share["role"],
                    "state": state}));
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
    kind: ShareKind,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    conversation_key: Option<String>,
    person: String,
    role: ShareRole,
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
    let project = match args.kind {
        ShareKind::Project => args
            .project
            .clone()
            .context("A project share names its project")?,
        ShareKind::Chat => {
            let key = args
                .conversation_key
                .as_deref()
                .context("A chat share names its conversation_key")?;
            ensure!(
                peer_identity(key).is_none(),
                "not_container: a chat shared with you is not yours to share"
            );
            machine_identity(key)
                .map(|(name, _)| name.to_owned())
                .context("not_container: only container projects and their chats can be shared")?
        }
    };
    ensure!(
        crate::machines::link::links().is_some_and(|links| links.get(&project).is_some()),
        "not_container: {project} is not a container project"
    );
    let share = shares::update(|store| {
        store.add(Share {
            id: shares::new_id()?,
            kind: args.kind,
            project,
            conversation_key: args.conversation_key.clone(),
            person: args.person.clone(),
            role: args.role,
            created_ms: chrono::Utc::now().timestamp_millis(),
        })
    })?;
    published();
    Ok(json!({ "share": given_json(&share) }))
}

fn set_role(args: &Value) -> Result<Value> {
    let id = text(args, "id").to_owned();
    let role: ShareRole = serde_json::from_value(args["role"].clone())?;
    let share = shares::update(|store| {
        let share = store
            .shares
            .iter_mut()
            .find(|share| share.id == id)
            .context("share_none: no such share")?;
        share.role = role;
        Ok(share.clone())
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

    fn conversation(session: &str) -> String {
        let inner = muxscope_protocol::serialized_key("conversation", &["claude", session]);
        muxscope_protocol::machine_key("groceries", &inner).unwrap()
    }

    #[test]
    fn what_a_person_returns_names_only_their_own() {
        let mine = conversation("a");
        let mut value = json!({"conversation_key": mine, "managed_by": "not a key",
            "cwd": "/home/georgi/x", "image_refs": ["/x.png"],
            "members": [mine, "junk"],
            "final_reference": {"record_id": "r", "digest": "d", "inode": 1, "machine": "groceries"}});
        wrap("georgi", &mut value);
        assert_eq!(
            peer_identity(value["conversation_key"].as_str().unwrap()),
            Some(("georgi", mine.as_str()))
        );
        assert!(value["managed_by"].is_null());
        assert!(value.get("cwd").is_none());
        assert!(value.get("image_refs").is_none());
        assert_eq!(value["members"].as_array().unwrap().len(), 1);
        assert_eq!(value["final_reference"]["peer"], "georgi");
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

    #[test]
    fn shared_projects_count_apart_from_this_persons() {
        let shared = |state: &str| {
            json!({"project": "groceries", "state": state,
            "shared": {"person": "georgi", "by": "Georgi"}})
        };
        let mut board = json!({
            "attention": [shared("question")],
            "running": [shared("running"), shared("running")],
            "ready": [{"project": "groceries", "state": "idle"}],
            "projects": [{"name": "groceries", "attention": 0, "running": 0, "ready": 1}],
        });
        shared_projects(&mut board);
        assert_eq!(
            board["projects"],
            json!([
                {"name": "groceries", "attention": 1, "running": 2, "ready": 0,
                    "person": "georgi", "shared_by": "Georgi"},
                {"name": "groceries", "attention": 0, "running": 0, "ready": 1},
            ])
        );
    }
}
