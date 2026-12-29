//! Merged sandbox listings (`list_sandboxes`, `list_agents`, `list_history`,
//! `teams`, `overview`, prompts) and the host's history metadata cache.

use super::attach::attach_pane;
use super::{Handle, Target, WRAPPING, link, one_moment, saved, state_name, wrap};
use crate::people::remote::text;
use crate::people::sandboxes::link::{Link, Links};
use crate::people::sandboxes::{
    Sandbox, Settings, cli, configured, is_chats, master_folder, places, provisioner, settings,
    ssh_hosts,
};
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use vendetta_protocol::rpc::people as wire;
use vendetta_protocol::rpc::plugins::PromptState;
use vendetta_protocol::{
    SandboxState, process_identity, prompt_sandbox, sandbox_identity, sandbox_key,
};

/// How long a sandbox may take to say what became of its prompts: less than
/// another worker waits for this one's answer (the coordinator's `LISTING_TIME`).
const PROMPTS_TIME: Duration = Duration::from_secs(5);

/// The sandboxes as `list_sandboxes` answers.
pub(in crate::people::sandboxes) fn sandbox_listing(links: &Links) -> Result<wire::SandboxList> {
    list_sandboxes(links)
}

pub(super) fn list_sandboxes(links: &Links) -> Result<wire::SandboxList> {
    let settings = links.settings()?;
    let context = cli::Sandboxes {
        // An image's currency needs no provisioner installed.
        runtime: provisioner::Runtime::new(&settings)
            .unwrap_or_else(|_| provisioner::Runtime::absent(&settings)),
        settings,
        state: vendetta_protocol_rt::state_directory(),
        instance: String::new(),
        built: cli::built_file(&vendetta_protocol_rt::state_directory()),
    };
    // An image built by an earlier install is not current, whatever runs
    // it: each runtime's image, read once.
    let mut images: std::collections::HashMap<String, Option<cli::Built>> =
        std::collections::HashMap::new();
    let mut built_for = |sandbox: &Sandbox| -> Option<cli::Built> {
        let runtime = cli::image_runtime(&context.settings, sandbox);
        images
            .entry(runtime.clone())
            .or_insert_with(|| {
                // A record's currency needs no provisioner installed.
                let images = cli::Sandboxes {
                    built: cli::built_file_for(&context.state, &runtime),
                    runtime: provisioner::Runtime::named(&context.settings, &runtime)
                        .unwrap_or_else(|_| provisioner::Runtime::absent_named(&runtime)),
                    ..context.clone()
                };
                images
                    .built()
                    .ok()
                    .flatten()
                    .filter(|built| cli::built_is_current(&images, built).unwrap_or(false))
            })
            .clone()
    };
    let sandboxes: Vec<wire::SandboxEntry> = links
        .all()
        .iter()
        .map(|link| {
            let known = link.known();
            // Only a sandbox whose agents run has any: a stopped one's last
            // snapshot is of agents that ended with it.
            let agents = match known.state {
                Some(SandboxState::Running | SandboxState::Unreachable) => {
                    link.snapshot().agents.len()
                }
                _ => 0,
            };
            // An attached sandbox's image is its host's business; one not
            // read yet has no image to call old.
            let current = link.sandbox.attached
                || !link.read()
                || built_for(&link.sandbox).as_ref().is_some_and(|built| {
                    match &link.sandbox.on_host {
                        // A host names its copy its own way.
                        Some((on, _)) => ssh_hosts::recorded(&context.state, on, &built.tag)
                            .is_some_and(|id| ssh_hosts::same_image(&id, &known.image)),
                        None => built.id == known.image,
                    }
                });
            let made = matches!(
                known.state,
                Some(SandboxState::Running | SandboxState::Stopped | SandboxState::Unreachable)
            );
            wire::SandboxEntry {
                name: link.sandbox.name.clone(),
                state: link.listed_state(),
                project: link.sandbox.name.clone(),
                repo: link.sandbox.repo.to_string_lossy().into_owned(),
                image: known.image,
                image_current: current,
                memory: link.sandbox.memory.clone(),
                agents: agents as u64,
                error: known.error,
                // Made from another image than this install's: update-all moves it.
                outdated: made && !current,
                on_host: link.sandbox.on_host.as_ref().map(|(on, _)| on.clone()),
                attached: link.sandbox.attached,
                runtime: match &link.sandbox.on_host {
                    Some((_, on_host)) => on_host.runtime.clone(),
                    None => link.sandbox.runtime.clone(),
                },
                // Every sandbox image is Linux; its runtime says, once asked.
                os: link
                    .platform()
                    .map_or_else(|| "linux".to_owned(), |platform| platform.os),
                tags: sandbox_tags(&context.settings, &link.sandbox),
                worker: None,
            }
        })
        .collect();
    // This worker itself, the place `host`.
    let tags = vendetta_base::config::load_current()
        .map(|config| config.worker.tags)
        .unwrap_or_default();
    Ok(wire::SandboxList {
        sandboxes,
        host: wire::HostPlace {
            os: std::env::consts::OS.to_owned(),
            tags,
        },
    })
}

/// A sandbox's owner tags, from the settings now.
pub fn tags_of(sandbox: &Sandbox) -> Vec<String> {
    settings(vendetta_base::config::running().map(ToOwned::to_owned))
        .map(|settings| sandbox_tags(&settings, sandbox))
        .unwrap_or_default()
}

/// A sandbox's owner tags: its host's, then its project's own.
pub(in crate::people::sandboxes) fn sandbox_tags(
    settings: &Settings,
    sandbox: &Sandbox,
) -> Vec<String> {
    let mut tags: Vec<String> = sandbox
        .on_host
        .as_ref()
        .and_then(|(on, _)| settings.hosts.get(on))
        .map(|on_host| on_host.tags.clone())
        .unwrap_or_default();
    for tag in settings
        .projects
        .get(&sandbox.name)
        .map(|project| project.tags.as_slice())
        .unwrap_or_default()
    {
        if !tags.contains(tag) {
            tags.push(tag.clone());
        }
    }
    tags
}

/// A sandbox agent's entry as the host lists it.
fn agent_entry(
    control: &mut dyn Handle,
    link: &Link,
    state: SandboxState,
    host_pane: Option<&str>,
    mut entry: Value,
) -> Option<Value> {
    let name = link.sandbox.name.clone();
    let inner = text(&entry, "process_key").to_owned();
    process_identity(&inner)?;
    sandbox_key(&name, text(&entry, "conversation_key"))?;
    let sandbox = json!({"name": name, "state": state_name(Some(state)), "pid": entry["pid"],
        "pane": entry["pane"], "window": entry["window"], "session": entry["tmux_session_id"],
        "host_pane": host_pane});
    let cwd = text(&entry, "cwd").to_owned();
    let saves = saved::saves(link, &entry);
    wrap(&name, &mut entry);
    entry["saves_messages"] = json!(saves);
    entry["saves_voice"] = json!(saves);
    entry["id"] = json!(control.sandbox_handle(Target {
        sandbox: name.clone(),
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
    entry["sandbox"] = sandbox;
    places::place_entry(link.own(), &mut entry);
    chats_marks(&link.sandbox, &cwd, &mut entry);
    Some(entry)
}

/// A person's Chats sandbox lists as Chats, and the agent in its Master's
/// folder, while they have a Master, is the Master. A sandbox never marks one.
fn chats_marks(sandbox: &Sandbox, cwd: &str, entry: &mut Value) {
    marks(
        is_chats(&sandbox.name),
        vendetta_agents::agents::master_start::on(),
        &sandbox.clone,
        cwd,
        entry,
    );
}

/// The project a sandbox agent's `entry` (as its sandbox lists it) is in
/// as the host lists it, and whether it is the Master there.
pub fn listed_as(sandbox: &Sandbox, entry: &Value) -> (String, bool) {
    let mut shown = json!({"project": sandbox.name});
    chats_marks(sandbox, text(entry, "cwd"), &mut shown);
    (text(&shown, "project").to_owned(), shown["master"] == true)
}

pub(super) fn marks(chats: bool, on: bool, clone: &std::path::Path, cwd: &str, entry: &mut Value) {
    let Some(map) = entry.as_object_mut() else {
        return;
    };
    map.remove("master");
    if !chats {
        return;
    }
    map.insert("project".into(), json!(vendetta_protocol::CHATS));
    if on && is_master_folder(clone, cwd) {
        map.insert("master".into(), json!(true));
        map.insert(
            "title".into(),
            json!(vendetta_agents::agents::listed::MASTER),
        );
    }
}

pub(super) fn is_master_folder(clone: &std::path::Path, cwd: &str) -> bool {
    !cwd.is_empty()
        && std::path::Path::new(cwd)
            .components()
            .eq(master_folder(clone).components())
}

pub(super) fn list_agents(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Value> {
    // The attach panes are the listing's own scan's.
    one_moment(control, |control| sandbox_agents(control, links, args))
}

fn sandbox_agents(control: &mut dyn Handle, links: &Arc<Links>, args: &Value) -> Result<Value> {
    let mut listing = control.call("list_agents", args.clone())?;
    let mut added = Vec::new();
    for link in links.all() {
        // The snapshot the link keeps: a listing never waits on a sandbox.
        let state = match link.known().state {
            Some(state @ (SandboxState::Running | SandboxState::Unreachable)) => state,
            _ => continue,
        };
        let host_pane = attach_pane(control, &link).map(|pane| pane.id);
        for entry in link.snapshot().agents {
            if let Some(entry) = agent_entry(control, &link, state, host_pane.as_deref(), entry) {
                added.push(entry);
            }
        }
    }
    marked(&mut added);
    in_host_teams(&mut listing, &mut added);
    crate::people::remote::extend(&mut listing, "agents", added);
    Ok(listing)
}

/// Sandbox agents in host managers' teams: a process key the host keeps
/// follows its agent to the conversation its provider since named, each is
/// listed with its host managers and mute too, and a host manager works for
/// its team while they do (`team_working`).
pub(super) fn in_host_teams(listing: &mut Value, added: &mut [Value]) {
    let named: Vec<(String, String)> = added
        .iter()
        .filter_map(|agent| {
            let process = agent["process_key"].as_str()?;
            let conversation = agent["conversation_key"].as_str()?;
            (process != conversation).then(|| (process.to_owned(), conversation.to_owned()))
        })
        .collect();
    vendetta_agents::agents::joining::rename(&named);
    let teams = vendetta_agents::agents::teams::current();
    let mutes = vendetta_agents::agents::mutes::current();
    let stored = |key: &str| !teams.managers_of(key).is_empty() || teams.is_manager(key);
    let (teams, mutes) = if named.iter().any(|(process, _)| stored(process))
        || named.iter().any(|(process, _)| mutes.contains(process))
    {
        let _ = vendetta_agents::agents::teams::update_now(|teams| Ok(teams.rename(&named)));
        let _ = vendetta_agents::agents::mutes::update_now(|mutes| {
            vendetta_agents::agents::kept::rename(mutes, &named);
            Ok(())
        });
        (
            vendetta_agents::agents::teams::current(),
            vendetta_agents::agents::mutes::current(),
        )
    } else {
        (teams, mutes)
    };
    let mut led = false;
    for agent in added.iter_mut() {
        let conversation = text(agent, "conversation_key").to_owned();
        let process = text(agent, "process_key").to_owned();
        // One starting for a host manager, before the sandbox answered.
        let joining = sandbox_identity(&process).and_then(|(sandbox, _)| {
            vendetta_agents::agents::joining::sandbox_member(sandbox, &process)
        });
        let keys = vendetta_agents::agents::joining::keys(&conversation, &process);
        let mut host = teams.managers_of_any(&keys);
        if let Some(manager) = &joining {
            host = vec![manager.as_str()];
            agent["muted"] = json!(true);
        }
        if host.is_empty() {
            continue;
        }
        led = true;
        let mut managers: Vec<Value> = agent["managers"].as_array().cloned().unwrap_or_default();
        for manager in host {
            if !managers.iter().any(|known| known == manager) {
                managers.push(json!(manager));
            }
        }
        agent["managers"] = Value::Array(managers);
        if keys.iter().any(|key| mutes.contains(key)) {
            agent["muted"] = json!(true);
        }
    }
    if !led {
        return;
    }
    let Some(host) = listing["agents"].as_array_mut() else {
        return;
    };
    let working: std::collections::HashSet<String> = host
        .iter()
        .chain(added.iter())
        .filter(|agent| vendetta_agents::agents::teams::works(agent))
        .filter_map(|agent| agent["conversation_key"].as_str().map(str::to_owned))
        .collect();
    vendetta_agents::agents::teams::mark_team_working(&teams, host, &working);
}

/// Which sandbox agents a project file declares is the host's to say: a
/// sandbox's own claim is dropped.
fn marked(entries: &mut [Value]) {
    for entry in entries.iter_mut() {
        if let Some(map) = entry.as_object_mut() {
            map.remove("declared");
        }
    }
    vendetta_agents::agents::bindings::mark(entries);
}

/// A sandbox's history: the link's snapshot, or the host's last copy before
/// the link has read one or while the sandbox is stopped, when its
/// conversations are all exited.
pub(super) fn sandbox_history(link: &Link, limit: usize) -> (SandboxState, Vec<Value>) {
    let cached = || -> Vec<Value> {
        std::fs::read(link.sandbox.history_cache())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| value["entries"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .map(cached_entry)
            .collect()
    };
    let (state, mut entries) = match link.known().state {
        Some(state @ (SandboxState::Running | SandboxState::Unreachable)) => {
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
        None => (SandboxState::Stopped, Vec::new()),
    };
    entries.truncate(limit);
    (state, entries)
}

/// Keeps the host's copy of a sandbox's history, as metadata only.
/// How long each call of a reply read through a link may take.
const REPLY_CALL: Duration = Duration::from_secs(5);

/// The newest final reply of sandbox agent `process` (a host-wrapped process
/// key), with its anchor, read through its link for a team update or alert,
/// as the host reads its own agents' transcripts: within `wait`, else none.
pub fn last_reply(process: &str, wait: Duration) -> Option<(String, String)> {
    let (name, inner) = sandbox_identity(process)?;
    let (name, inner) = (name.to_owned(), inner.to_owned());
    let links = crate::people::sandboxes::link::links()?;
    let (answer, answered) = std::sync::mpsc::sync_channel(1);
    vendetta_instance::Builder::new()
        .name("sandbox-reply".into())
        .spawn(move || {
            let read = (|| -> Result<Value> {
                let mut lease = link(&links, &name)?.lease()?;
                let id = crate::people::remote::inner_handle(
                    |method, params| lease.call(method, params, REPLY_CALL),
                    &inner,
                    false,
                )?;
                lease.call(
                    "read_agent_history",
                    json!({"id": id, "limit": 1}),
                    REPLY_CALL,
                )
            })();
            let _ = answer.send(read);
        })
        .ok()?;
    let history: vendetta_protocol::rpc::conversation::AgentHistory =
        serde_json::from_value(answered.recv_timeout(wait).ok()?.ok()?).ok()?;
    let last = history.messages.last().filter(|message| !message.owner)?;
    if chrono::Utc::now().timestamp_millis() - last.ts_ms > 5 * 60 * 1000 {
        return None;
    }
    let anchor = last
        .anchor
        .clone()
        .unwrap_or_else(|| vendetta_protocol::reference::reply_anchor(&last.text));
    Some((last.text.clone(), anchor))
}

pub(crate) fn save_history(sandbox: &Sandbox, entries: &[Value]) {
    let keep: Vec<Value> = entries.iter().map(history_metadata).collect();
    let _ = write_cache(&sandbox.history_cache(), &json!({"entries": keep}));
}

/// What the host keeps of a sandbox's history entry: identity and
/// presentation, as its own journal keeps, never prompts or replies.
pub(super) fn history_metadata(entry: &Value) -> Value {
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
pub(super) fn cached_entry(mut entry: Value) -> Value {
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

/// The marker a sandbox entry's `server` carries on the host.
pub use vendetta_protocol::history::SANDBOX_SERVER as ENTRY_SERVER;

fn history_entry(
    control: &mut dyn Handle,
    link: &Link,
    state: SandboxState,
    mut entry: Value,
) -> Option<Value> {
    let name = link.sandbox.name.clone();
    let inner_conversation = text(&entry, "conversation_key").to_owned();
    let inner_process = text(&entry, "process_key").to_owned();
    process_identity(&inner_process)?;
    sandbox_key(&name, &inner_conversation)?;
    let sandbox = json!({"name": name, "state": state_name(Some(state)), "pid": entry["pid"],
        "pane": entry["pane"], "window": "", "session": entry["tmux_session"],
        "host_pane": Value::Null});
    let cwd = text(&entry, "cwd").to_owned();
    let saves = saved::saves(link, &entry);
    wrap(&name, &mut entry);
    entry["saves_messages"] = json!(saves);
    entry["saves_voice"] = json!(saves);
    entry["id"] = json!(control.sandbox_handle(Target {
        sandbox: name.clone(),
        key: inner_conversation,
        history: true,
    }));
    entry["pid"] = json!(0);
    entry["server"] = json!(format!("{ENTRY_SERVER}{name}"));
    entry["pane"] = json!("");
    entry["tmux_session"] = json!("");
    entry["project"] = json!(name);
    entry["sandbox"] = sandbox;
    places::place_entry(link.own(), &mut entry);
    chats_marks(&link.sandbox, &cwd, &mut entry);
    Some(entry)
}

/// How long a running sandbox may take to answer for conversations named by
/// key (`VENDETTA_TEST_SANDBOX_NAMED_CALL_MS`).
const NAMED_CALL: Duration = Duration::from_secs(10);

/// What a sandbox has of conversations named by key: its own entries, the
/// host's keys of others it still records, and whether that is all of them,
/// as the host's copy holds only its newest.
struct Named {
    state: SandboxState,
    entries: Vec<Value>,
    recorded: Value,
    whole: bool,
}

/// The sandbox's entries of the conversations `keys` names (its own keys):
/// a running one is asked, as its listing holds only its newest journals of
/// the week while it resumes one of any age; another's from the host's copy.
fn sandbox_named(link: &Link, keys: &[&str]) -> Result<Named> {
    match link.known().state {
        Some(state @ SandboxState::Running) => {
            let mut entries = Vec::new();
            let mut whole = true;
            let mut recorded = json!([]);
            for keys in keys.chunks(256) {
                let listed = link
                    .call(
                        "list_history",
                        json!({"conversation_keys": keys}),
                        vendetta_protocol::deadline("SANDBOX_NAMED_CALL", NAMED_CALL),
                    )
                    // A read: the caller may ask again, so its connection stays.
                    .map_err(|error| {
                        anyhow::anyhow!("sandbox_unreachable: {}: {error:#}", link.sandbox.name)
                    })?;
                whole &= listed["incomplete"] != true;
                crate::people::remote::take_recorded(&mut recorded, &listed);
                entries.extend(listed["entries"].as_array().cloned().unwrap_or_default());
            }
            super::wrap(&link.sandbox.name, &mut recorded);
            Ok(Named {
                state,
                entries,
                recorded,
                whole,
            })
        }
        _ => {
            let (state, mut entries) = sandbox_history(link, usize::MAX);
            entries.retain(|entry| keys.contains(&text(entry, "conversation_key")));
            let whole = entries.len() >= keys.len();
            Ok(Named {
                state,
                entries,
                recorded: Value::Null,
                whole,
            })
        }
    }
}

/// The conversations `list_history`'s `args` name by key.
fn named_in(args: &Value) -> Vec<&str> {
    crate::people::remote::keys_in(args, &["conversation_key", "conversation_keys"])
}

/// Whether `list_history`'s `args` name a sandbox's conversation.
pub(super) fn names_a_sandbox(args: &Value) -> bool {
    named_in(args)
        .iter()
        .any(|key| sandbox_identity(key).is_some())
}

pub(super) fn list_history(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Value> {
    let mut listing = control.call("list_history", args.clone())?;
    let limit = args["limit"].as_u64().unwrap_or(256).clamp(1, 2000) as usize;
    let mut added = Vec::new();
    let named = named_in(args);
    let mut linked = std::collections::BTreeSet::new();
    for link in links.all() {
        let (state, entries) = if named.is_empty() {
            sandbox_history(&link, limit)
        } else {
            let inner: Vec<&str> = named
                .iter()
                .filter_map(|key| sandbox_identity(key))
                .filter(|(name, _)| *name == link.sandbox.name)
                .map(|(_, inner)| inner)
                .collect();
            if inner.is_empty() {
                continue;
            }
            let found = sandbox_named(&link, &inner)?;
            linked.insert(link.sandbox.name.clone());
            crate::people::remote::add_recorded(&mut listing, found.recorded);
            if !found.whole {
                listing["incomplete"] = json!(true);
            }
            (found.state, found.entries)
        };
        for entry in entries {
            if let Some(entry) = history_entry(control, &link, state, entry) {
                added.push(entry);
            }
        }
    }
    // A sandbox that exists and is not linked now may still hold its own.
    let mut unlinked = named
        .iter()
        .filter_map(|key| sandbox_identity(key))
        .map(|(name, _)| name)
        .filter(|name| !linked.contains(*name))
        .peekable();
    if unlinked.peek().is_some()
        && links.settings().map_or(true, |settings| {
            unlinked.any(|name| settings.projects.contains_key(name))
        })
    {
        listing["incomplete"] = json!(true);
    }
    marked(&mut added);
    crate::people::remote::extend(&mut listing, "entries", added);
    crate::people::remote::sort_history(&mut listing);
    Ok(listing)
}

pub(super) fn teams(control: &mut dyn Handle, links: &Arc<Links>, args: &Value) -> Result<Value> {
    let mut listing = control.call("teams", args.clone())?;
    for link in links.all() {
        if link.known().state != Some(SandboxState::Running) {
            continue;
        }
        {
            let mut theirs = json!({"teams": link.snapshot().teams});
            wrap(&link.sandbox.name, &mut theirs);
            if let (Some(ours), Some(theirs)) =
                (listing["teams"].as_array_mut(), theirs["teams"].as_array())
            {
                ours.extend(theirs.iter().cloned());
            }
            // Each sandbox member's managers, in the order its teams list.
            for team in theirs["teams"].as_array().into_iter().flatten() {
                let Some(manager) = team["manager"].as_str() else {
                    continue;
                };
                for member in team["members"].as_array().into_iter().flatten() {
                    let Some(member) = member.as_str() else {
                        continue;
                    };
                    if let Some(managers) = listing["managers"].as_object_mut() {
                        let list = managers.entry(member).or_insert_with(|| json!([]));
                        if let Some(list) = list.as_array_mut() {
                            list.push(json!(manager));
                        }
                    }
                }
            }
        }
    }
    Ok(listing)
}

/// Every linked sandbox's prompts, as the worker's `prompts` lists them
/// after its own: keys wrapped, ids `NAME:<id>`. Who sent one is the
/// sandbox's to say, so a sender's conversation is left out.
pub fn sandbox_prompts() -> Vec<PromptState> {
    let Some(links) = crate::people::sandboxes::link::links() else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for link in links.all() {
        if link.known().state != Some(SandboxState::Running) {
            continue;
        }
        let mut prompts = link.snapshot().prompts;
        if !link.sandbox.attached {
            prompts.retain(|prompt| !saved::is_ours(prompt));
        }
        all.extend(theirs(&link.sandbox.name, prompts));
    }
    all
}

/// Conversation keys of live sandbox agents that are working (`teams::works`),
/// wrapped as `machine:<sandbox>:...`, read from each link's snapshot.
pub fn working_sandbox_agents() -> std::collections::HashSet<String> {
    let Some(links) = crate::people::sandboxes::link::links() else {
        return std::collections::HashSet::new();
    };
    let mut working = std::collections::HashSet::new();
    for link in links.all() {
        if !matches!(
            link.known().state,
            Some(SandboxState::Running | SandboxState::Unreachable)
        ) {
            continue;
        }
        for entry in link.snapshot().agents {
            if !vendetta_agents::agents::teams::works(&entry) {
                continue;
            }
            if let Some(key) = entry["conversation_key"]
                .as_str()
                .filter(|k| !k.is_empty())
                .and_then(|k| vendetta_protocol::sandbox_key(&link.sandbox.name, k))
            {
                working.insert(key);
            }
            if let Some(key) = entry["process_key"]
                .as_str()
                .filter(|k| !k.is_empty())
                .and_then(|k| vendetta_protocol::sandbox_key(&link.sandbox.name, k))
            {
                working.insert(key);
            }
        }
    }
    working
}

/// Sandbox `name`'s prompts as it lists them, as the worker's own.
fn theirs(name: &str, prompts: Vec<Value>) -> Vec<PromptState> {
    let mut listed = json!({"prompts": prompts});
    for prompt in listed["prompts"].as_array_mut().into_iter().flatten() {
        if let Some(origin) = prompt.get_mut("origin").and_then(Value::as_object_mut) {
            origin.remove("conversation_key");
        }
    }
    WRAPPING.wrap_answer(name, "prompts", &mut listed);
    let Value::Array(prompts) = listed["prompts"].take() else {
        return Vec::new();
    };
    prompts
        .into_iter()
        .filter_map(|prompt| serde_json::from_value(prompt).ok())
        .collect()
}

/// The sandbox prompts among `ids`, asked of each sandbox now, all at once: its
/// last listing may be older than the prompt. And the ids of each that did not
/// answer: only one known to be stopped or removed holds none any more.
pub fn prompts_by_id(ids: &[String]) -> (Vec<PromptState>, Vec<String>) {
    match crate::people::sandboxes::link::links() {
        Some(links) => prompts_of(&links, ids),
        None => (
            Vec::new(),
            ids.iter()
                .filter(|id| prompt_sandbox(id).is_some())
                .cloned()
                .collect(),
        ),
    }
}

/// Why no link names sandbox `name`: it was removed, once the settings say so.
fn unlinked(links: &Links, name: &str) -> anyhow::Error {
    let state = vendetta_protocol_rt::state_directory();
    match links.settings() {
        Ok(settings) if !configured(&settings, &state).iter().any(|s| s.name == name) => {
            anyhow!("sandbox_stopped: {name} was removed")
        }
        Ok(_) => anyhow!("sandbox_unreachable: {name} is not linked yet"),
        Err(unread) => unread,
    }
}

pub(in crate::people::sandboxes) fn prompts_of(
    links: &Links,
    ids: &[String],
) -> (Vec<PromptState>, Vec<String>) {
    let mut asked: std::collections::BTreeMap<&str, Vec<&String>> = Default::default();
    for id in ids {
        if let Some((name, _)) = prompt_sandbox(id) {
            asked.entry(name).or_default().push(id);
        }
    }
    let time = vendetta_protocol::deadline("SANDBOX_PROMPTS", PROMPTS_TIME);
    let answers: Vec<_> = std::thread::scope(|scope| {
        let asking: Vec<_> = asked
            .into_iter()
            .map(|(name, ids)| {
                let ask = move || match links.get(name) {
                    Some(link) => link.call("prompts", json!({}), time),
                    None => Err(unlinked(links, name)),
                };
                (name, ids, vendetta_instance::scoped(scope, ask))
            })
            .collect();
        asking
            .into_iter()
            .map(|(name, ids, ask)| (name, ids, ask.join()))
            .collect()
    });
    let (mut listed, mut unanswered) = (Vec::new(), Vec::new());
    for (name, ids, answer) in answers {
        match answer {
            Ok(Ok(mut answer)) => {
                let prompts = answer["prompts"].as_array_mut().map(std::mem::take);
                listed.extend(
                    theirs(name, prompts.unwrap_or_default())
                        .into_iter()
                        .filter(|prompt| ids.contains(&&prompt.prompt)),
                );
            }
            Ok(Err(error)) if error.to_string().starts_with("sandbox_stopped:") => {}
            _ => unanswered.extend(ids.into_iter().cloned()),
        }
    }
    (listed, unanswered)
}

pub(super) fn overview(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Value> {
    one_moment(control, |control| sandbox_overview(control, links, args))
}

fn sandbox_overview(control: &mut dyn Handle, links: &Arc<Links>, args: &Value) -> Result<Value> {
    let mut board = control.call("overview", args.clone())?;
    for link in links.all() {
        if link.known().state != Some(SandboxState::Running) {
            continue;
        }
        let Some(theirs) = link.snapshot().overview else {
            continue;
        };
        let host_pane = attach_pane(control, &link).map(|pane| pane.id);
        for section in crate::people::remote::SECTIONS {
            for entry in theirs[section].as_array().cloned().unwrap_or_default() {
                let mut entry = entry;
                if section == "ended" {
                    let name = link.sandbox.name.clone();
                    let inner = text(&entry, "conversation_key").to_owned();
                    let cwd = text(&entry, "cwd").to_owned();
                    wrap(&name, &mut entry);
                    entry["id"] = json!(control.sandbox_handle(Target {
                        sandbox: name.clone(),
                        key: inner,
                        history: true
                    }));
                    entry["pid"] = json!(0);
                    entry["pane"] = json!("");
                    entry["sandbox"] = json!({"name": name, "state": "running", "pid": 0, "pane": "",
                        "window": "", "session": "", "host_pane": Value::Null});
                    chats_marks(&link.sandbox, &cwd, &mut entry);
                } else {
                    entry["window"] = json!("");
                    entry["tmux_session_id"] = json!("");
                    let Some(converted) = agent_entry(
                        control,
                        &link,
                        SandboxState::Running,
                        host_pane.as_deref(),
                        entry,
                    ) else {
                        continue;
                    };
                    entry = converted;
                }
                marked(std::slice::from_mut(&mut entry));
                if let Some(list) = board[section].as_array_mut() {
                    list.push(entry);
                }
            }
        }
    }
    crate::people::remote::sort_overview(&mut board);
    Ok(board)
}
