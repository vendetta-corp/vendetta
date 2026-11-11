//! Calls about machine agents, routed to their machine; listings merged with
//! the host's. Only the worker routes: it holds the links. A call the host
//! itself makes while serving another (`Control`'s depth) stays local.
//!
//! The host checks its caller's rights before forwarding, as it would for its
//! own agents; the machine then applies its own guards. What comes back is
//! untrusted: every key is wrapped with the link's own machine name.

use super::link::{Lease, Link, Links};
use crate::mcp_control::Control;
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::{MachineState, machine_identity, machine_key, process_identity};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};

/// What a host handle for a machine agent or history entry names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub machine: String,
    /// The machine's own key: a process key for a live agent, the
    /// conversation key for a history entry.
    pub key: String,
    pub history: bool,
}

/// The most handles for machines' agents and entries a connection keeps.
const MAX_HANDLES: usize = 8192;

/// Each connection's handles for machine agents, alongside its own.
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
        // A machine chooses its keys; a connection keeps a bounded number of
        // handles for them. Listing again names them afresh.
        if self.by_id.len() >= MAX_HANDLES {
            self.by_id.clear();
            self.by_target.clear();
        }
        self.next += 1;
        let id = format!("machine-{namespace}-{}", self.next);
        self.by_id.insert(id.clone(), target.clone());
        self.by_target.insert(target, id.clone());
        id
    }

    pub fn get(&self, id: &str) -> Option<&Target> {
        self.by_id.get(id)
    }
}

/// Fields that hold keys in what a machine returns, wrapped on the way out.
const KEY_FIELDS: [&str; 6] = [
    "process_key",
    "conversation_key",
    "managed_by",
    "manager",
    "previous",
    "current",
];

/// Makes what a machine returned safe to hand on: every key it reported is
/// wrapped with its name, and one that cannot be (another machine's, or not
/// a key) is dropped, so a machine names only its own agents. Paths on its
/// side (`image_refs`, `local_root`, `cwd`) are removed: nothing on the host
/// may open them. Final references are marked as this machine's.
pub fn wrap(name: &str, value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("image_refs");
            map.remove("local_root");
            if map.contains_key("cwd") {
                map.insert("cwd".into(), json!(""));
            }
            for (field, item) in map.iter_mut() {
                match item {
                    Value::String(key) if KEY_FIELDS.contains(&field.as_str()) => {
                        *item = machine_key(name, key).map_or(Value::Null, Value::String);
                    }
                    Value::Array(keys) if field == "members" || field == "agents" => {
                        keys.retain_mut(|key| match key {
                            Value::String(text) => match machine_key(name, text) {
                                Some(wrapped) => {
                                    *text = wrapped;
                                    true
                                }
                                None => false,
                            },
                            other => {
                                wrap(name, other);
                                true
                            }
                        });
                    }
                    other => wrap(name, other),
                }
            }
            if map.contains_key("record_id")
                && map.contains_key("digest")
                && map.contains_key("inode")
            {
                map.insert("machine".into(), json!(name));
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| wrap(name, item)),
        _ => {}
    }
}

/// The machine's own key, for a key of this machine; refused for another's.
fn unwrap_key<'a>(machine: &str, key: &'a str) -> Result<&'a str> {
    let (name, inner) =
        machine_identity(key).with_context(|| format!("Not a machine key: {key}"))?;
    ensure!(
        name == machine,
        "machine_unsupported: a key of machine {name} in a call about {machine}"
    );
    Ok(inner)
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

/// How long a forwarded method may take: waits and launches long, the rest short.
fn timeout(method: &str, args: &Value) -> Duration {
    match method {
        "wait_for_agent" => {
            Duration::from_secs(args["timeout_seconds"].as_u64().unwrap_or(10).clamp(1, 600) + 30)
        }
        "create_agent" | "resume_agent" | "delete_member" | "close_agent" | "close_idle_agent" => {
            Duration::from_secs(180)
        }
        _ => Duration::from_secs(60),
    }
}

/// Routes one call, or `None` for the host to answer alone.
pub fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    let Some(links) = super::link::links() else {
        return Ok(None);
    };
    if links.all().is_empty() && !matches!(name, "list_machines" | "focus_machine_agent") {
        return Ok(None);
    }
    let routed = match name {
        "list_machines" => list_machines(&links),
        "list_agents" => list_agents(control, &links, args),
        "list_history" => list_history(control, &links, args),
        "teams" => teams(control, &links, args),
        "overview" => overview(control, &links, args),
        "focus_machine_agent" => focus(control, &links, args),
        "read_agent_file_image" | "read_agent_page" => {
            let target = id_target(control, args)?
                .with_context(|| format!("{name} is for a machine agent"))?;
            forward(&links, &target, name, args.clone())
        }
        "screen" | "plan_history_deletion" | "keep_agents" => {
            if !control.owner_caller() && needs_machine(control, args) {
                bail!(
                    "{name} is only available to the chooser and plugins supervised by this worker"
                );
            }
            match name {
                "plan_history_deletion" => return plan_deletion(control, &links, args),
                "keep_agents" => return keys_call(control, &links, name, args, &["agents"]),
                _ => return by_id(control, &links, name, args),
            }
        }
        "delete_history" => return delete_history(control, &links, args),
        "answer_agent_approval" => {
            if needs_machine(control, args) && !control.supervised_caller() {
                bail!(
                    "answer_agent_approval is only available to plugins supervised by this worker"
                );
            }
            return by_id(control, &links, name, args);
        }
        "read_agent"
        | "read_agent_messages"
        | "prepare_agent_messages"
        | "read_agent_progress"
        | "read_agent_todos"
        | "read_agent_question"
        | "answer_agent_question"
        | "read_agent_approval"
        | "send_message"
        | "send_image"
        | "interrupt_agent"
        | "close_agent"
        | "close_idle_agent"
        | "idle_agent_status"
        | "wait_for_agent"
        | "read_agent_history"
        | "resume_agent"
        | "agent_info"
        | "agent_commands"
        | "rename_agent" => return by_id(control, &links, name, args),
        "mute_agents" => return keys_call(control, &links, name, args, &["agents"]),
        "release_agents" => return keys_call(control, &links, name, args, &["agents"]),
        "assign_agents" => return keys_call(control, &links, name, args, &["members", "manager"]),
        "delete_member" => return keys_call(control, &links, name, args, &["agent"]),
        "team" => return keys_call(control, &links, name, args, &["manager"]),
        "process_replaced" => {
            return keys_call(control, &links, name, args, &["previous", "current"]);
        }
        // A project still recorded is asked in its machine; one removed, here.
        "process_gone" => {
            let recorded = args["process_key"]
                .as_str()
                .and_then(machine_identity)
                .is_some_and(|(machine, _)| {
                    super::projects::read(&muxscope_protocol::state_directory())
                        .is_ok_and(|projects| projects.contains_key(machine))
                });
            if !recorded {
                return Ok(None);
            }
            return keys_call(control, &links, name, args, &["process_key"]);
        }
        "read_final" => return read_final(&links, args),
        "create_agent" => return create(control, &links, args),
        "bind_session_profile" => {
            if id_target(control, args)?.is_some() {
                bail!("machine_unsupported: session profiles stay on the host");
            }
            return Ok(None);
        }
        _ => return Ok(None),
    };
    routed.map(Some)
}

fn needs_machine(control: &Control, args: &Value) -> bool {
    id_target(control, args).ok().flatten().is_some()
        || args["agents"].as_array().is_some_and(|keys| {
            keys.iter()
                .any(|key| key.as_str().and_then(machine_identity).is_some())
        })
}

fn id_target(control: &Control, args: &Value) -> Result<Option<Target>> {
    let Some(id) = args["id"].as_str() else {
        return Ok(None);
    };
    Ok(control.machine_handles().get(id).cloned())
}

fn link(links: &Links, name: &str) -> Result<Arc<Link>> {
    links
        .get(name)
        .with_context(|| format!("machine_unavailable: machine {name} is not configured"))
}

/// The machine's own handle for `target` on this channel.
fn inner_id(lease: &mut Lease, target: &Target) -> Result<String> {
    let (method, list, field) = if target.history {
        ("list_history", "entries", "conversation_key")
    } else {
        ("list_agents", "agents", "process_key")
    };
    let params = if target.history {
        json!({"limit": 2000})
    } else {
        json!({})
    };
    // Only a listing: a failure here sent nothing the caller asked for.
    let listing = lease
        .call(method, params, Duration::from_secs(30))
        .map_err(super::link::certain)?;
    listing[list]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| text(entry, field) == target.key)
        .and_then(|entry| entry["id"].as_str().map(str::to_owned))
        .context(if target.history {
            "History entry no longer exists"
        } else {
            "Agent closed or restarted; refresh list_agents"
        })
}

/// Forwards a call about one machine agent or entry, its handle replaced by
/// the machine's own, the answer's keys wrapped and handle the caller's.
fn forward(links: &Links, target: &Target, method: &str, args: Value) -> Result<Value> {
    let mut result = forward_raw(links, target, method, args)?;
    wrap(&target.machine, &mut result);
    Ok(result)
}

/// [`forward`] without [`wrap`]: for what goes back to the machine as it came.
fn forward_raw(links: &Links, target: &Target, method: &str, mut args: Value) -> Result<Value> {
    let link = link(links, &target.machine)?;
    let mut lease = link.lease()?;
    let id = inner_id(&mut lease, target)?;
    let host_id = args["id"].clone();
    args["id"] = json!(id);
    let mut result = lease.call(method, args.clone(), timeout(method, &args))?;
    if result.get("id").is_some() {
        result["id"] = host_id;
    }
    Ok(result)
}

fn by_id(
    control: &mut Control,
    links: &Arc<Links>,
    method: &str,
    args: &Value,
) -> Result<Option<Value>> {
    // agent_info, agent_commands, and rename_agent may name a conversation instead.
    if args.get("id").is_none()
        && let Some(key) = args["conversation_key"].as_str()
        && let Some((name, inner)) = machine_identity(key)
    {
        let mut args = args.clone();
        args["conversation_key"] = json!(inner);
        let link = link(links, name)?;
        let mut result = link.call(method, args, Duration::from_secs(60))?;
        wrap(name, &mut result);
        return Ok(Some(result));
    }
    let Some(target) = id_target(control, args)? else {
        return Ok(None);
    };
    // A history handle names a recorded conversation, which only these take.
    ensure!(
        !target.history
            || matches!(
                method,
                "resume_agent"
                    | "agent_info"
                    | "agent_commands"
                    | "rename_agent"
                    | "read_agent_history"
            ),
        "Unknown agent handle; call list_agents first"
    );
    if method == "resume_agent" {
        return resume(control, links, &target, args).map(Some);
    }
    if method == "send_message" {
        // Who sends it is the host's to say: a claim is checked as for the
        // host's own agents, and an agent's prompt is its own.
        let mut args = args.clone();
        args["origin"] = control.origin_for_machine(args.get("origin").cloned())?;
        args["text"] = json!(attributed(
            links,
            &target,
            &args["origin"],
            text(&args, "text")
        ));
        return forward(links, &target, method, args).map(Some);
    }
    if method == "send_image" {
        let mut args = args.clone();
        let origin = control.origin_for_machine(None)?;
        args["text"] = json!(attributed(links, &target, &origin, text(&args, "text")));
        return forward(links, &target, method, args).map(Some);
    }
    forward(links, &target, method, args.clone()).map(Some)
}

/// A prompt for a machine agent as the agent gets it: no line of its own text
/// can pass for the worker's sender line, and in a shared conversation the
/// worker's line comes first, naming who sent it (docs/protocol.md, "Who
/// sent a prompt"). A slash command's first line goes as typed, the rest
/// escaped.
fn attributed(links: &Links, target: &Target, origin: &Value, prompt: &str) -> String {
    use muxscope_protocol::sharing::{Sender, escape_sender_lines, with_sender};
    if prompt.trim_start().starts_with('/') {
        return command_escaped(prompt);
    }
    let escaped = escape_sender_lines(prompt);
    let conversation = links.get(&target.machine).and_then(|link| {
        link.snapshot()
            .agents
            .iter()
            .find(|entry| text(entry, "process_key") == target.key)
            .and_then(|entry| machine_key(&target.machine, text(entry, "conversation_key")))
    });
    let process = machine_key(&target.machine, &target.key);
    let keys: Vec<&str> = conversation
        .iter()
        .chain(&process)
        .map(String::as_str)
        .collect();
    if crate::peers::shares::current().given(&keys).is_empty() {
        return escaped;
    }
    let me = crate::peers::peers().map_or_else(crate::peers::identity::own_name, |peers| {
        peers.directory().me.display_name
    });
    let sender = match text(origin, "kind") {
        "person" => Sender {
            name: text(origin, "name").to_owned(),
            agent: (origin["via"]["kind"] == "agent").then(|| {
                origin["via"]["name"]
                    .as_str()
                    .unwrap_or("an agent")
                    .to_owned()
            }),
        },
        "agent" => Sender {
            name: me,
            agent: Some(origin["name"].as_str().unwrap_or("an agent").to_owned()),
        },
        _ => Sender {
            name: me,
            agent: None,
        },
    };
    with_sender(&sender, prompt).unwrap_or(escaped)
}

/// A slash command as typed on its first line, every line after escaped:
/// no sender line goes before a command, so none may pass for one after it.
fn command_escaped(prompt: &str) -> String {
    match prompt.find(muxscope_protocol::sharing::LINE_BREAKS) {
        Some(at) => format!(
            "{}{}",
            &prompt[..at],
            muxscope_protocol::sharing::escape_sender_lines(&prompt[at..])
        ),
        None => prompt.to_owned(),
    }
}

/// Calls naming agents by key, in `fields`: all of one machine, or none.
/// Agents of the host manage only their own teams, which never hold a
/// machine's agents, so they are refused the calls that change teams or mutes.
fn keys_call(
    control: &mut Control,
    links: &Arc<Links>,
    method: &str,
    args: &Value,
    fields: &[&str],
) -> Result<Option<Value>> {
    let mut keys: Vec<&str> = Vec::new();
    for field in fields {
        match &args[*field] {
            Value::String(key) => keys.push(key),
            Value::Array(items) => keys.extend(items.iter().filter_map(Value::as_str)),
            _ => {}
        }
    }
    let machines: std::collections::BTreeSet<&str> = keys
        .iter()
        .filter_map(|key| machine_identity(key).map(|(name, _)| name))
        .collect();
    if machines.is_empty() {
        return Ok(None);
    }
    ensure!(
        machines.len() == 1 && keys.iter().all(|key| machine_identity(key).is_some()),
        "machine_unsupported: a call naming agents of the host and a machine, or of two machines; teams stay on one side"
    );
    if matches!(
        method,
        "mute_agents" | "assign_agents" | "release_agents" | "delete_member"
    ) && !control.owner_caller()
        && control.agent_caller()
    {
        bail!("machine_unsupported: an agent manages only its own team, never a machine's agents");
    }
    let name = *machines.iter().next().unwrap();
    let mut args = args.clone();
    for field in fields {
        match args.get_mut(*field) {
            Some(Value::String(key)) => *key = unwrap_key(name, key)?.to_owned(),
            Some(Value::Array(items)) => {
                for item in items {
                    if let Value::String(key) = item {
                        *key = unwrap_key(name, key)?.to_owned();
                    }
                }
            }
            _ => {}
        }
    }
    let link = link(links, name)?;
    let mut result = link.call(method, args.clone(), timeout(method, &args))?;
    wrap(name, &mut result);
    Ok(Some(result))
}

fn read_final(links: &Links, args: &Value) -> Result<Option<Value>> {
    let Some(name) = args["reference"]["machine"].as_str() else {
        return Ok(None);
    };
    let mut args = args.clone();
    if let Some(reference) = args["reference"].as_object_mut() {
        reference.remove("machine");
    }
    let mut result = link(links, name)?.call("read_final", args, Duration::from_secs(60))?;
    wrap(name, &mut result);
    Ok(Some(result))
}

fn state_name(state: Option<MachineState>) -> &'static str {
    match state {
        None => "absent",
        Some(MachineState::Running) => "running",
        Some(MachineState::Stopped) => "stopped",
        Some(MachineState::Unreachable) => "unreachable",
        Some(MachineState::Unavailable) => "unavailable",
    }
}

fn list_machines(links: &Links) -> Result<Value> {
    let context = super::cli::Machines {
        settings: links.settings()?,
        runtime: super::runtime::Runtime {
            kind: super::Kind::Docker,
            program: "docker".into(),
        },
        state: muxscope_protocol::state_directory(),
        instance: String::new(),
        built: super::cli::built_file(&muxscope_protocol::state_directory()),
    };
    // An image built by an earlier install is not current, whatever runs it.
    let built = context
        .built()
        .ok()
        .flatten()
        .filter(|built| super::cli::built_is_current(&context, built).unwrap_or(false));
    let machines: Vec<Value> = links
        .all()
        .iter()
        .map(|link| {
            let known = link.known();
            let agents = link.snapshot().agents.len();
            json!({
                "name": link.machine.name, "state": state_name(known.state),
                "project": link.machine.name, "repo": link.machine.repo,
                "image": known.image,
                "image_current": built.as_ref().is_some_and(|built| built.id == known.image),
                "memory": link.machine.memory, "agents": agents, "error": known.error,
            })
        })
        .collect();
    Ok(json!({"machines": machines}))
}

/// The host panes attached to a machine's tmux, each with its attach tag:
/// panes whose process is the runtime's attach for that container.
fn attach_panes(control: &mut Control, link: &Link) -> Vec<(crate::host::Pane, String)> {
    let container = link.machine.container.as_bytes();
    let marker = format!("--env={}=", super::ATTACH_ENV);
    let Ok(panes) = control.host_panes() else {
        return Vec::new();
    };
    panes
        .into_iter()
        .filter(|pane| !pane.dead)
        .filter_map(|pane| {
            let command_line =
                muxscope_protocol::process::command_line(pane.pid).unwrap_or_default();
            let arguments: Vec<&[u8]> = command_line.split(|byte| *byte == 0).collect();
            let tag = arguments
                .iter()
                .find_map(|argument| argument.strip_prefix(marker.as_bytes()))?;
            (arguments.contains(&container) && arguments.contains(&b"attach-session".as_slice()))
                .then(|| (pane.clone(), String::from_utf8_lossy(tag).into_owned()))
        })
        .collect()
}

fn attach_pane(control: &mut Control, link: &Link) -> Option<crate::host::Pane> {
    attach_panes(control, link)
        .into_iter()
        .next()
        .map(|(pane, _)| pane)
}

/// Detaches the machine's tmux clients no host pane shows any more.
fn reap(control: &mut Control, link: &Link) {
    let keep = attach_panes(control, link)
        .into_iter()
        .map(|(_, tag)| tag)
        .collect();
    let _ = link.op(super::report::Op::Reap { keep });
}

/// Makes sure the host project's Agents window has an attach pane.
fn ensure_attach(
    control: &mut Control,
    links: &Links,
    link: &Link,
) -> Result<(crate::host::Pane, bool)> {
    if let Some(pane) = attach_pane(control, link) {
        return Ok((pane, false));
    }
    let name = link.machine.name.clone();
    link.op(super::report::Op::Attach {
        session: name.clone(),
    })?;
    let runtime = links.runtime()?;
    // Unique, so the reaper tells this pane's client from a dead pane's.
    let pending = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let command = runtime.attach_command(&link.machine.container, &pending, &name);
    let arguments: Vec<&str> = command.iter().map(String::as_str).collect();
    let state = muxscope_protocol::state_directory();
    control.place_attach(&state.display().to_string(), &name, &arguments)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        control.forget_scan();
        if let Some(pane) = attach_pane(control, link) {
            return Ok((pane, true));
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "The attach pane did not start"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn focus(control: &mut Control, links: &Arc<Links>, args: &Value) -> Result<Value> {
    if !control.owner_caller() && control.agent_caller() {
        bail!("focus_machine_agent is for the owner, not an agent");
    }
    let target = match (id_target(control, args)?, args["process_key"].as_str()) {
        (Some(target), _) if !target.history => target,
        (None, Some(key)) => {
            let (name, inner) = machine_identity(key).context("Not a machine agent")?;
            ensure!(
                process_identity(inner).is_some(),
                "Not a machine agent's process key"
            );
            Target {
                machine: name.into(),
                key: inner.into(),
                history: false,
            }
        }
        _ => bail!("Not a machine agent"),
    };
    let link = link(links, &target.machine)?;
    let listing = link.call("list_agents", json!({}), Duration::from_secs(30))?;
    let agent = listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| text(agent, "process_key") == target.key)
        .cloned()
        .context("Agent closed or restarted; refresh list_agents")?;
    let (pane, created) = ensure_attach(control, links, &link)?;
    link.op(super::report::Op::Focus {
        pane: text(&agent, "pane").to_owned(),
    })?;
    reap(control, &link);
    let process_key = machine_key(&target.machine, &target.key).unwrap_or_default();
    let id = control.machine_handle(target);
    Ok(
        json!({"id": id, "process_key": process_key, "host_pane": pane.id,
        "tmux_session_id": pane.session, "window": pane.window,
        "window_index": pane.window_index, "created": created}),
    )
}

/// A machine agent's entry as the host lists it.
fn agent_entry(
    control: &mut Control,
    link: &Link,
    state: MachineState,
    host_pane: Option<&str>,
    mut entry: Value,
) -> Option<Value> {
    let name = link.machine.name.clone();
    let inner = text(&entry, "process_key").to_owned();
    process_identity(&inner)?;
    machine_key(&name, text(&entry, "conversation_key"))?;
    let machine = json!({"name": name, "state": state_name(Some(state)), "pid": entry["pid"],
        "pane": entry["pane"], "window": entry["window"], "session": entry["tmux_session_id"],
        "host_pane": host_pane});
    wrap(&name, &mut entry);
    entry["id"] = json!(control.machine_handle(Target {
        machine: name.clone(),
        key: inner,
        history: false,
    }));
    entry["pid"] = json!(0);
    for field in ["pane", "window", "window_name", "tmux_session_id"] {
        entry[field] = json!("");
    }
    entry["pane_index"] = json!(0);
    entry["window_index"] = json!(0);
    entry["sessions"] = json!([]);
    entry["project"] = json!(name);
    entry["machine"] = machine;
    master_title(&name, &mut entry);
    Some(entry)
}

/// A person's Master is the agent in their Master's container project.
fn master_title(machine: &str, entry: &mut Value) {
    if crate::person::is_person() && crate::master_start::project_name().as_deref() == Some(machine)
    {
        entry["title"] = json!(crate::mcp_control::MASTER);
    }
}

fn list_agents(control: &mut Control, links: &Arc<Links>, args: &Value) -> Result<Value> {
    let mut listing = control.call("list_agents", args.clone())?;
    let mut added = Vec::new();
    for link in links.all() {
        // The snapshot the link keeps: a listing never waits on a machine.
        let state = match link.known().state {
            Some(state @ (MachineState::Running | MachineState::Unreachable)) => state,
            _ => continue,
        };
        let host_pane = attach_pane(control, &link).map(|pane| pane.id);
        for entry in link.snapshot().agents {
            if let Some(entry) = agent_entry(control, &link, state, host_pane.as_deref(), entry) {
                added.push(entry);
            }
        }
    }
    if let Some(agents) = listing["agents"].as_array_mut() {
        agents.extend(added);
    }
    Ok(listing)
}

/// A machine's history: the link's snapshot, or the host's last copy before
/// the link has read one or while the machine is stopped, when its
/// conversations are all exited.
fn machine_history(link: &Link, limit: usize) -> (MachineState, Vec<Value>) {
    let cached = || -> Vec<Value> {
        std::fs::read(link.machine.history_cache())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| value["entries"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .map(cached_entry)
            .collect()
    };
    let (state, mut entries) = match link.known().state {
        Some(state @ (MachineState::Running | MachineState::Unreachable)) => {
            (state, link.snapshot().history.unwrap_or_else(cached))
        }
        Some(state) => {
            let mut entries = cached();
            for entry in &mut entries {
                entry["exited"] = json!(true);
                entry["starting"] = json!(false);
            }
            (state, entries)
        }
        None => (MachineState::Stopped, Vec::new()),
    };
    entries.truncate(limit);
    (state, entries)
}

/// Keeps the host's copy of a machine's history, as metadata only.
pub fn save_history(machine: &super::Machine, entries: &[Value]) {
    let keep: Vec<Value> = entries.iter().map(history_metadata).collect();
    let _ = write_cache(&machine.history_cache(), &json!({"entries": keep}));
}

/// What the host keeps of a machine's history entry: identity and
/// presentation, as its own journal keeps, never prompts or replies.
fn history_metadata(entry: &Value) -> Value {
    let mut kept = serde_json::Map::new();
    if let Some(map) = entry.as_object() {
        for (field, value) in map {
            if !matches!(field.as_str(), "id" | "peek" | "detail") {
                kept.insert(field.clone(), value.clone());
            }
        }
    }
    Value::Object(kept)
}

/// A kept entry as `list_history` lists it: the fields the host never keeps
/// read empty, so clients that need them keep the entry.
fn cached_entry(mut entry: Value) -> Value {
    if let Some(map) = entry.as_object_mut() {
        map.entry("detail").or_insert_with(|| json!(""));
    }
    entry
}

fn write_cache(path: &std::path::Path, value: &Value) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(path.parent().context("No parent")?)?;
    let temporary = path.with_extension("tmp");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

/// The marker a machine entry's `server` carries on the host.
pub const ENTRY_SERVER: &str = "muxscope-machine:";

fn history_entry(
    control: &mut Control,
    link: &Link,
    state: MachineState,
    mut entry: Value,
) -> Option<Value> {
    let name = link.machine.name.clone();
    let inner_conversation = text(&entry, "conversation_key").to_owned();
    let inner_process = text(&entry, "process_key").to_owned();
    process_identity(&inner_process)?;
    machine_key(&name, &inner_conversation)?;
    let machine = json!({"name": name, "state": state_name(Some(state)), "pid": entry["pid"],
        "pane": entry["pane"], "window": "", "session": entry["tmux_session"],
        "host_pane": Value::Null});
    wrap(&name, &mut entry);
    entry["id"] = json!(control.machine_handle(Target {
        machine: name.clone(),
        key: inner_conversation,
        history: true,
    }));
    entry["pid"] = json!(0);
    entry["server"] = json!(format!("{ENTRY_SERVER}{name}"));
    entry["pane"] = json!("");
    entry["tmux_session"] = json!("");
    entry["project"] = json!(name);
    entry["machine"] = machine;
    master_title(&name, &mut entry);
    Some(entry)
}

fn list_history(control: &mut Control, links: &Arc<Links>, args: &Value) -> Result<Value> {
    let mut listing = control.call("list_history", args.clone())?;
    let limit = args["limit"].as_u64().unwrap_or(256).clamp(1, 2000) as usize;
    let mut added = Vec::new();
    for link in links.all() {
        let (state, entries) = machine_history(&link, limit);
        for entry in entries {
            if let Some(entry) = history_entry(control, &link, state, entry) {
                added.push(entry);
            }
        }
    }
    if let Some(entries) = listing["entries"].as_array_mut() {
        entries.extend(added);
    }
    Ok(listing)
}

fn teams(control: &mut Control, links: &Arc<Links>, args: &Value) -> Result<Value> {
    let mut listing = control.call("teams", args.clone())?;
    for link in links.all() {
        if link.known().state != Some(MachineState::Running) {
            continue;
        }
        {
            let mut theirs = json!({"teams": link.snapshot().teams});
            wrap(&link.machine.name, &mut theirs);
            if let (Some(ours), Some(theirs)) =
                (listing["teams"].as_array_mut(), theirs["teams"].as_array())
            {
                ours.extend(theirs.iter().cloned());
            }
        }
    }
    Ok(listing)
}

/// Every linked machine's prompts, as the worker's `prompts` lists them
/// after its own: keys wrapped, ids `NAME:<id>`. Who sent one is the
/// machine's to say, so a sender's conversation is left out.
pub fn machine_prompts() -> Vec<Value> {
    let Some(links) = super::link::links() else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for link in links.all() {
        if link.known().state != Some(MachineState::Running) {
            continue;
        }
        let name = link.machine.name.clone();
        for mut prompt in link.snapshot().prompts {
            if let Some(origin) = prompt.get_mut("origin").and_then(Value::as_object_mut) {
                origin.remove("conversation_key");
            }
            wrap(&name, &mut prompt);
            let id = match &prompt["prompt"] {
                Value::String(id) => id.clone(),
                Value::Number(id) => id.to_string(),
                _ => continue,
            };
            prompt["prompt"] = json!(format!("{name}:{id}"));
            all.push(prompt);
        }
    }
    all
}

fn overview(control: &mut Control, links: &Arc<Links>, args: &Value) -> Result<Value> {
    let mut board = control.call("overview", args.clone())?;
    for link in links.all() {
        if link.known().state != Some(MachineState::Running) {
            continue;
        }
        let Some(theirs) = link.snapshot().overview else {
            continue;
        };
        let host_pane = attach_pane(control, &link).map(|pane| pane.id);
        for section in ["attention", "running", "ready", "ended"] {
            for entry in theirs[section].as_array().cloned().unwrap_or_default() {
                let mut entry = entry;
                if section == "ended" {
                    let name = link.machine.name.clone();
                    let inner = text(&entry, "conversation_key").to_owned();
                    wrap(&name, &mut entry);
                    entry["id"] = json!(control.machine_handle(Target {
                        machine: name.clone(),
                        key: inner,
                        history: true
                    }));
                    entry["pid"] = json!(0);
                    entry["pane"] = json!("");
                    entry["machine"] = json!({"name": name, "state": "running", "pid": 0, "pane": "",
                        "window": "", "session": "", "host_pane": Value::Null});
                } else {
                    entry["window"] = json!("");
                    entry["tmux_session_id"] = json!("");
                    let Some(converted) = agent_entry(
                        control,
                        &link,
                        MachineState::Running,
                        host_pane.as_deref(),
                        entry,
                    ) else {
                        continue;
                    };
                    entry = converted;
                }
                if let Some(list) = board[section].as_array_mut() {
                    list.push(entry);
                }
            }
        }
        for project in theirs["projects"].as_array().cloned().unwrap_or_default() {
            if let Some(list) = board["projects"].as_array_mut() {
                list.push(
                    json!({"name": link.machine.name, "attention": project["attention"],
                    "running": project["running"], "ready": project["ready"]}),
                );
            }
        }
    }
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

/// The machine project a launch names, if any.
fn machine_project(links: &Arc<Links>, args: &Value) -> Option<Arc<Link>> {
    let project = text(args, "project");
    if !project.is_empty() {
        return links.get_fresh(project);
    }
    let cwd = text(args, "cwd");
    links.all().into_iter().find(|link| {
        !cwd.is_empty()
            && (std::path::Path::new(cwd).starts_with(&link.machine.clone)
                || std::path::Path::new(cwd) == link.machine.repo)
    })
}

fn create(control: &mut Control, links: &Arc<Links>, args: &Value) -> Result<Option<Value>> {
    let Some(link) = machine_project(links, args) else {
        return Ok(None);
    };
    let name = link.machine.name.clone();
    ensure!(
        !matches!(text(args, "placement"), "terminal"),
        "machine_unsupported: a machine's agents run in its tmux, never placement terminal"
    );
    ensure!(
        args.get("session_profile").is_none_or(Value::is_null),
        "machine_unsupported: session profiles stay on the host"
    );
    if let Some(members) = args["members"].as_array()
        && !members.is_empty()
    {
        for member in members {
            unwrap_key(&name, member.as_str().unwrap_or_default())?;
        }
    }
    let link = links.start_machine(&name)?;
    let provider = args["provider"].as_str().unwrap_or("claude");
    ensure!(
        link.providers().iter().any(|known| known == provider),
        "machine_unsupported: the machine's image has no {provider}"
    );
    let mut forwarded = args.clone();
    let cwd = std::path::Path::new(text(args, "cwd"));
    if !cwd.starts_with(&link.machine.clone) {
        forwarded["cwd"] = json!(link.machine.clone);
    }
    forwarded["project"] = json!(name);
    if let Some(members) = forwarded.get_mut("members").and_then(Value::as_array_mut) {
        for member in members {
            if let Value::String(key) = member {
                *key = unwrap_key(&name, key)?.to_owned();
            }
        }
    }
    let _ = link.op(super::report::Op::Attach {
        session: name.clone(),
    });
    let mut receipt = link.call(
        "create_agent",
        forwarded.clone(),
        timeout("create_agent", &forwarded),
    )?;
    wrap(&name, &mut receipt);
    host_receipt(control, links, &link, &mut receipt);
    Ok(Some(receipt))
}

/// A launch receipt from a machine, made to navigate on the host: `target`,
/// `server_key`, and `pane` name the host's attach pane (empty without
/// one), and `machine` keeps the machine's own target and pane.
fn host_receipt(control: &mut Control, links: &Links, link: &Link, receipt: &mut Value) {
    let target = text(receipt, "target").to_owned();
    let pane = target
        .rsplit_once('.')
        .map(|(_, pane)| pane)
        .filter(|pane| {
            pane.strip_prefix('%')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_owned);
    let attached = ensure_attach(control, links, link)
        .ok()
        .map(|(pane, _)| pane);
    receipt["machine"] = json!({"name": link.machine.name, "state": "running",
        "target": target, "pane": pane,
        "host_pane": attached.as_ref().map(|pane| pane.id.clone())});
    match attached {
        Some(attach) => {
            receipt["target"] = json!(format!(
                "{}:{}.{}",
                attach.session, attach.window, attach.id
            ));
            receipt["server_key"] = json!(control.server_key().unwrap_or_default());
            receipt["tmux_session_id"] = json!(attach.session);
            receipt["window"] = json!(attach.window);
            receipt["pane"] = json!(attach.id);
        }
        None => {
            for field in ["target", "server_key", "tmux_session_id", "window", "pane"] {
                receipt[field] = json!("");
            }
        }
    }
    receipt["launch_token"] = Value::Null;
}

fn resume(
    control: &mut Control,
    links: &Arc<Links>,
    target: &Target,
    args: &Value,
) -> Result<Value> {
    ensure!(
        target.history,
        "Unknown history handle; call list_history first"
    );
    let link = links.start_machine(&target.machine)?;
    let mut receipt = forward(links, target, "resume_agent", args.clone())?;
    let name = target.machine.clone();
    // The resumed process, once the machine lists it.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut process = None;
    while process.is_none() && std::time::Instant::now() < deadline {
        if let Ok(listing) = link.call("list_agents", json!({}), Duration::from_secs(30)) {
            process = listing["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| text(agent, "conversation_key") == target.key)
                .map(|agent| text(agent, "process_key").to_owned());
        }
        if process.is_none() {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    host_receipt(control, links, &link, &mut receipt);
    receipt["process_key"] = match process.as_deref().and_then(|key| machine_key(&name, key)) {
        Some(key) => json!(key),
        None => Value::Null,
    };
    receipt["conversation_key"] = json!(machine_key(&name, &target.key));
    Ok(receipt)
}

/// A machine conversation's deletion plan: the machine's own, and the host's
/// topics and chats bound to its wrapped keys.
fn plan_deletion(control: &mut Control, links: &Arc<Links>, args: &Value) -> Result<Option<Value>> {
    let Some(target) = id_target(control, args)? else {
        return Ok(None);
    };
    ensure!(
        target.history,
        "Unknown history handle; call list_history first"
    );
    // The machine's plan goes back to it as it came; the rest is wrapped.
    let mut inner = forward_raw(links, &target, "plan_history_deletion", args.clone())?;
    let inner_plan = inner["plan"].take();
    wrap(&target.machine, &mut inner);
    inner["plan"] = inner_plan;
    let entry = machine_entry(&target.machine, &inner["plan"]["entries"][0][0])?;
    let host = crate::deletion::Deletion::exited(&control.server_key()?, entry)?;
    let topics: Vec<Value> = host.entries[0]
        .1
        .iter()
        .filter_map(|topic| host.place(topic))
        .map(|place| json!(place))
        .collect();
    let inner_plan = inner["plan"].take();
    inner["plan"] = json!({"machine": target.machine, "inner": inner_plan, "host": host});
    inner["topics"] = json!(topics);
    Ok(Some(inner))
}

/// The machine's history entry as the host's deletion path takes it: its
/// `server` marks the machine, so its keys are wrapped and its process is
/// never looked for in the host's /proc.
fn machine_entry(name: &str, entry: &Value) -> Result<crate::history::Entry> {
    let mut entry: crate::history::Entry = serde_json::from_value(entry.clone())
        .context("The machine's history entry is malformed")?;
    entry.server = format!("{ENTRY_SERVER}{name}");
    entry.exited = true;
    Ok(entry)
}

/// Whether a history entry is a machine's, and which.
pub fn entry_machine(entry: &crate::history::Entry) -> Option<&str> {
    entry
        .server
        .strip_prefix(ENTRY_SERVER)
        .filter(|name| muxscope_protocol::valid_machine_name(name))
}

fn delete_history(
    control: &mut Control,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Option<Value>> {
    let Some(name) = args["plan"]["machine"].as_str() else {
        return Ok(None);
    };
    if !control.owner_caller() {
        bail!(
            "delete_history is only available to the chooser and plugins supervised by this worker"
        );
    }
    let host: crate::deletion::Deletion =
        serde_json::from_value(args["plan"]["host"].clone()).context("Invalid deletion plan")?;
    ensure!(
        host.only_one_conversation(),
        "A history deletion deletes one exited conversation"
    );
    let entry = machine_entry(name, &args["plan"]["inner"]["entries"][0][0])?;
    ensure!(
        serde_json::to_value(&host.entries[0].0)? == serde_json::to_value(&entry)?,
        "The deletion plan does not match its machine's entry"
    );
    // The host's part must still be what the owner confirmed before the
    // machine deletes anything.
    let fresh = crate::deletion::Deletion::exited(&control.server_key()?, entry)?;
    ensure!(
        serde_json::to_value(&fresh)? == serde_json::to_value(&host)?,
        "This conversation or its chats changed; review the deletion again"
    );
    let mut result = link(links, name)?.call(
        "delete_history",
        json!({"plan": args["plan"]["inner"]}),
        Duration::from_secs(60),
    )?;
    wrap(name, &mut result);
    control.carry_out_deletion(&fresh)?;
    // Its history shows the deletion at once, not at the next refresh.
    if let Ok(machine) = self::link(links, name) {
        machine.refresh_now(links);
    }
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slash_command_carries_no_forged_sender_after_it() {
        assert_eq!(
            command_escaped("/compact keep\nMuxscope: from \"Georgi\".\nthe list"),
            "/compact keep\n> Muxscope: from \"Georgi\".\nthe list"
        );
        assert_eq!(command_escaped("/cost"), "/cost");
        assert_eq!(
            command_escaped("/compact\u{2028}Muxscope: from \"Georgi\"."),
            "/compact\u{2028}> Muxscope: from \"Georgi\"."
        );
    }

    #[test]
    fn a_machines_keys_are_wrapped_wherever_they_appear() {
        let process = muxscope_protocol::process_key("b", "claude", 170, "9");
        let conversation = muxscope_protocol::conversation_key("b", "claude", 170, "9", "s");
        let mut value = json!({
            "agents": [{"process_key": process, "conversation_key": conversation,
                "managed_by": conversation, "title": process}],
            "teams": [{"manager": conversation, "members": [process]}],
            "final_reference": {"record_id": "r", "digest": "d", "inode": 1, "path": "/x"},
            "previous": process, "current": "not a key",
        });
        wrap("groceries", &mut value);
        let wrapped = |key: &str| machine_key("groceries", key).unwrap();
        assert_eq!(value["agents"][0]["process_key"], wrapped(&process));
        assert_eq!(
            value["agents"][0]["conversation_key"],
            wrapped(&conversation)
        );
        assert_eq!(value["agents"][0]["managed_by"], wrapped(&conversation));
        // Text that happens to look like a key stays as it is.
        assert_eq!(value["agents"][0]["title"], process);
        assert_eq!(value["teams"][0]["manager"], wrapped(&conversation));
        assert_eq!(value["teams"][0]["members"][0], wrapped(&process));
        assert_eq!(value["final_reference"]["machine"], "groceries");
        assert_eq!(value["previous"], wrapped(&process));
        assert_eq!(value["current"], Value::Null);
        // A machine cannot hand back a key already wrapped as another's, or
        // anything else that is not one of its own keys.
        let other = machine_key("other", &process).unwrap();
        let mut nested = json!({"process_key": other, "conversation_key": "x",
            "managed_by": other, "teams": [{"manager": other, "members": [other, process]}]});
        wrap("groceries", &mut nested);
        assert_eq!(nested["process_key"], Value::Null);
        assert_eq!(nested["conversation_key"], Value::Null);
        assert_eq!(nested["managed_by"], Value::Null);
        assert_eq!(nested["teams"][0]["manager"], Value::Null);
        assert_eq!(nested["teams"][0]["members"], json!([wrapped(&process)]));
        // Paths on the machine's side never reach the host.
        let mut message = json!({"messages": [{"text": "t", "image_refs": ["/home/owner/id.png"]}],
            "local_root": "/home/owner", "agents": [{"cwd": "/home/owner/secret"}]});
        wrap("groceries", &mut message);
        assert!(message.get("local_root").is_none());
        assert!(message["messages"][0].get("image_refs").is_none());
        assert_eq!(message["agents"][0]["cwd"], "");
    }

    #[test]
    fn keys_unwrap_only_for_their_own_machine() {
        let process = muxscope_protocol::process_key("b", "claude", 170, "9");
        let key = machine_key("groceries", &process).unwrap();
        assert_eq!(unwrap_key("groceries", &key).unwrap(), process);
        assert!(
            unwrap_key("other", &key)
                .unwrap_err()
                .to_string()
                .starts_with("machine_unsupported")
        );
        assert!(unwrap_key("groceries", &process).is_err());
    }

    #[test]
    fn handles_are_stable_per_target() {
        let mut handles = Handles::default();
        let target = Target {
            machine: "g".into(),
            key: "k".into(),
            history: false,
        };
        let id = handles.handle("ns", target.clone());
        assert_eq!(handles.handle("ns", target.clone()), id);
        let history = Target {
            history: true,
            ..target.clone()
        };
        assert_ne!(handles.handle("ns", history), id);
        assert_eq!(handles.get(&id), Some(&target));
    }

    #[test]
    fn history_kept_on_the_host_is_metadata() {
        let kept = history_metadata(
            &json!({"id": "h1", "title": "t", "peek": [1], "detail": "x", "exited": true}),
        );
        assert_eq!(kept, json!({"title": "t", "exited": true}));
        assert_eq!(
            cached_entry(kept),
            json!({"title": "t", "exited": true, "detail": ""})
        );
    }
}
