//! A person's side of what the admin shares (and a machine's): the shared
//! plugin folder the admin's proxy keeps, which this user's Claude loads
//! (`CLAUDE_CODE_PLUGIN_DIRS`), and its live sessions kept in step with it.
//!
//! Claude reads a plugin's skills and MCP servers when a session starts or
//! its plugins reload. A change to the shared skills reloads each idle
//! session's plugins (`/reload-plugins`, no cost: the conversation and its
//! cache stay). New or removed MCP servers change the session's tools, which
//! Claude reloads only when asked to (`--force`, the next message is not
//! cached): only at the admin's request, for this person's sessions that
//! predate the change, each once idle, never one working, asking, or awaiting
//! approval, and never again on its own. A reload is confirmed by the Mod
//! registering again, as a plugin reload restarts it; then its chat gets a
//! one-line note. A session the reload cannot reach (no Mod connection, or
//! the reload is refused or never confirmed) gets one note to restart the
//! conversation instead, once, never again and never after a reload.
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// How often the pass runs; `VENDETTA_TEST_SHARED_TICK_MS` in a test.
const TICK: Duration = Duration::from_secs(2);
/// How long a dispatched reload has to show the Mod registering again.
const CONFIRM: Duration = Duration::from_secs(30);
/// An idle session is reloaded once it has stayed idle this long;
/// `VENDETTA_TEST_SHARED_SETTLED_MS` in a test.
const SETTLED: Duration = Duration::from_secs(3);
/// The digest of nothing shared.
const EMPTY: &str = "e3b0c44298fc1c14";
const NOTES: usize = 64;
/// Refusals of an idle session's reload before it is given up on.
const REFUSALS: u8 = 5;
/// How long after a request the host follows its machines' reloads.
const FOLLOW: Duration = Duration::from_secs(24 * 3600);
/// How long an admin's request that found nothing waits for the server
/// change it was made for.
const ARM: Duration = Duration::from_secs(30);

/// This worker's shared folder, if its Claude loads one: only a machine's
/// mount. The admin's Claude has its own; a person's run only in machines.
pub(super) fn local_dir() -> Option<PathBuf> {
    std::env::var_os(crate::people::machines::INSIDE_ENV)
        .is_some()
        .then(|| Path::new(crate::claude_proxy::MOUNT).join("shared"))
}

/// A person's shared folder as the admin's proxy keeps it in each of their
/// machines' targets: the same picks in each, so any one shows them.
fn person_shared() -> Option<PathBuf> {
    let person = crate::people::person::current()?;
    let mut folders: Vec<PathBuf> = std::fs::read_dir(person.root.join("targets/machines"))
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(crate::claude_proxy::SHARED))
        .filter(|path| path.join("plugin").is_dir())
        .collect();
    folders.sort();
    folders.into_iter().next()
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Digests {
    skills: String,
    mcp: String,
}

fn digests(dir: &Path) -> Option<(Digests, i64)> {
    let path = dir.join("state.json");
    let state: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let modified = std::fs::metadata(&path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    Some((
        Digests {
            skills: state["skills"].as_str()?.to_owned(),
            mcp: state["mcp"].as_str()?.to_owned(),
        },
        modified,
    ))
}

#[derive(Clone, Debug)]
struct Pending {
    force: bool,
    from: Option<String>,
    id: String,
    conversation_key: String,
    provider: String,
    pid: u32,
    start: String,
    /// When it went out, and the Mod's helper then.
    dispatched: Option<(Instant, Option<String>)>,
    idle_since: Option<Instant>,
    refusals: u8,
}

#[derive(Default)]
struct Reloader {
    seen: Option<Digests>,
    /// Sessions that started before this (ms) predate the shared servers.
    mcp_since_ms: i64,
    /// Sessions whose plugins reloaded since the current servers.
    loaded: BTreeMap<String, String>,
    /// Sessions told to restart for new tools: told once, never again.
    told: BTreeSet<String>,
    pending: BTreeMap<String, Pending>,
    /// Stale sessions and pending reloads, as the last pass counted them.
    stale: usize,
    notes: VecDeque<(u64, String, String)>,
    next_note: u64,
    /// Machines' reloads this host follows, and the last note of each it took.
    machines: BTreeMap<String, u64>,
    machine_counts: BTreeMap<String, (u64, u64)>,
    follow_until: Option<Instant>,
    /// An admin's request that found nothing yet, until when, and from whom.
    armed: Option<(Instant, Option<String>)>,
}

fn reloader() -> &'static Mutex<Reloader> {
    static RELOADER: OnceLock<Mutex<Reloader>> = OnceLock::new();
    RELOADER.get_or_init(Mutex::default)
}

/// One live session of this user with a Mod bridge, outside machines and shares.
#[derive(Clone, Debug)]
struct Session {
    id: String,
    /// Its harness, which names its helper's native records.
    provider: String,
    process_key: String,
    conversation_key: String,
    pid: u32,
    start: String,
    started_ms: i64,
    idle: bool,
}

fn sessions(client: &vendetta_protocol::Client) -> Result<Vec<Session>> {
    let listed = client.call_timeout("list_agents", json!({}), Duration::from_secs(20))?;
    Ok(listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|agent| {
            agent["provider"]
                .as_str()
                .is_some_and(|id| crate::agents::harness::capabilities(id).has_mod)
                && agent.get("shared").is_none()
        })
        .filter_map(|agent| {
            let process_key = agent["process_key"].as_str()?.to_owned();
            if vendetta_protocol::machine_identity(&process_key).is_some() {
                return None;
            }
            let pid = u32::try_from(agent["pid"].as_u64()?).ok()?;
            let start = vendetta_protocol::process::process_start(pid);
            let started_ms = vendetta_protocol::process::started_ms(&start)?;
            Some(Session {
                id: agent["id"].as_str()?.to_owned(),
                provider: agent["provider"].as_str()?.to_owned(),
                conversation_key: agent["conversation_key"]
                    .as_str()
                    .unwrap_or(&process_key)
                    .to_owned(),
                process_key,
                pid,
                start,
                started_ms,
                idle: matches!(agent["state"].as_str(), Some("idle" | "input"))
                    && agent["question_pending"] != true,
            })
        })
        .collect())
}

/// The Mod's helper for harness `provider`'s process: a plugin reload starts a new one.
fn helper(provider: &str, pid: u32, start: &str) -> Option<String> {
    let prefix = vendetta_harness::native::record_prefix(provider, pid, start);
    let native = |path: &std::path::Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".json"))
    };
    crate::listing::list(&vendetta_protocol::state_directory(), native)?
        .into_iter()
        .filter_map(|(path, metadata)| {
            let name = path.file_name()?.to_str()?.to_owned();
            let rest = name
                .strip_prefix(&prefix)?
                .strip_suffix(".json")?
                .to_owned();
            let modified = metadata.modified().ok()?;
            Some((modified, rest))
        })
        .max()
        .map(|(_, rest)| rest)
}

/// Starts the pass that keeps this user's sessions in step with the shared
/// folder, and, on a person's host, follows its machines' reloads.
pub(crate) fn start(publish: Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>) {
    let _ = std::thread::Builder::new()
        .name("shared-reload".into())
        .spawn(move || {
            loop {
                std::thread::sleep(crate::worker::timer("SHARED_TICK", TICK));
                match pass() {
                    Ok(true) => {
                        publish(&vendetta_protocol::Event::Agents);
                        publish(&vendetta_protocol::Event::Notes);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        let text = format!("{error:#}");
                        if !text.contains("Connection refused") {
                            eprintln!("Shared tools: {text}");
                        }
                    }
                }
            }
        });
}

fn client() -> Result<vendetta_protocol::Client> {
    vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "shared-reload")
}

/// One pass. Returns whether a reload finished, so listings and chats hear.
fn pass() -> Result<bool> {
    let mut changed = follow_machines();
    let Some(dir) = local_dir() else {
        return Ok(changed);
    };
    let Some((current, modified)) = digests(&dir) else {
        return Ok(changed);
    };
    let client = client()?;
    let live = sessions(&client)?;
    let mut work = Vec::new();
    let before_waiting = forced(&reloader().lock().unwrap());
    {
        let mut state = reloader().lock().unwrap();
        observe(&mut state, &current, modified, &live);
        let alive: BTreeSet<&str> = live.iter().map(|s| s.process_key.as_str()).collect();
        state.pending.retain(|key, _| alive.contains(key.as_str()));
        state.loaded.retain(|key, _| alive.contains(key.as_str()));
        state.told.retain(|key| alive.contains(key.as_str()));
        let since = state.mcp_since_ms;
        state.stale = live
            .iter()
            .filter(|session| stale(&state, session, &current, since))
            .count();
        for session in &live {
            let Some(pending) = state.pending.get_mut(&session.process_key) else {
                continue;
            };
            pending.id = session.id.clone();
            if !session.idle {
                pending.idle_since = None;
                continue;
            }
            let since = *pending.idle_since.get_or_insert_with(Instant::now);
            if pending.dispatched.is_none()
                && since.elapsed() >= crate::worker::timer("SHARED_SETTLED", SETTLED)
            {
                work.push((session.process_key.clone(), pending.clone()));
            }
        }
    }
    for (key, pending) in work {
        let before = helper(&pending.provider, pending.pid, &pending.start);
        // No Mod connection: nothing can reload it in place.
        if before.is_none() {
            let mut state = reloader().lock().unwrap();
            changed |= give_up(&mut state, &key, &current.mcp);
            continue;
        }
        let text = if pending.force {
            "/reload-plugins --force"
        } else {
            "/reload-plugins"
        };
        let sent = client.call_timeout(
            "send_message",
            json!({"id": pending.id, "text": text, "require_idle": true}),
            Duration::from_secs(20),
        );
        let mut state = reloader().lock().unwrap();
        let Some(entry) = state.pending.get_mut(&key) else {
            continue;
        };
        match sent {
            // Refused before it went out: waits for idle again, until it has
            // been refused too often while reading idle.
            Ok(receipt) if receipt["submitted"] != true => {
                entry.idle_since = None;
                entry.refusals += 1;
                if entry.refusals >= REFUSALS {
                    eprintln!("Shared tools: the reload of {key} was refused {REFUSALS} times");
                    changed |= give_up(&mut state, &key, &current.mcp);
                }
            }
            // Out, or uncertain: the plugin reload restarts the Mod, whose
            // reply is lost with it. Never sent again; the Mod confirms it.
            _ => entry.dispatched = Some((Instant::now(), before)),
        }
    }
    // Confirmations: the Mod registered again after the command.
    let mut state = reloader().lock().unwrap();
    let mut done = Vec::new();
    for (key, pending) in &state.pending {
        let Some((at, before)) = &pending.dispatched else {
            continue;
        };
        let now = helper(&pending.provider, pending.pid, &pending.start);
        if now.is_some() && now != *before {
            done.push((key.clone(), true));
        } else if at.elapsed() >= CONFIRM {
            done.push((key.clone(), false));
        }
    }
    for (key, confirmed) in done {
        if !confirmed {
            eprintln!("Shared tools: the reload of {key} was not confirmed; it is not sent again");
            changed |= give_up(&mut state, &key, &current.mcp);
            continue;
        }
        let Some(pending) = state.pending.remove(&key) else {
            continue;
        };
        if pending.force {
            state.loaded.insert(key.clone(), current.mcp.clone());
            let from = pending.from.unwrap_or_else(|| "the admin".into());
            note(
                &mut state,
                &pending.conversation_key,
                &format!("Reloaded to pick up new tools from {from}"),
            );
            changed = true;
        }
    }
    let waiting = forced(&state);
    changed |= waiting != before_waiting;
    Ok(changed)
}

/// The shared folder as it is now: a server change starts a new "predates"
/// (sessions that started before it), a skill change queues a plain reload
/// of every session, and an admin's request that came before the change
/// arrived applies to it. Both the pass and a request run it, so a request
/// that comes before the pass has seen a delivery judges by what is there.
fn observe(state: &mut Reloader, current: &Digests, modified: i64, live: &[Session]) {
    match state.seen.clone() {
        None => state.mcp_since_ms = modified,
        Some(seen) => {
            if seen.mcp != current.mcp {
                state.mcp_since_ms = modified;
                state.loaded.clear();
                if let Some((until, from)) = state.armed.take()
                    && Instant::now() < until
                {
                    for session in live {
                        if stale(state, session, current, modified) {
                            queue(state, session, true, from.as_deref());
                        }
                    }
                }
            }
            // Skills changed: every idle session reloads, at no cost.
            if seen.skills != current.skills {
                for session in live {
                    queue(state, session, false, None);
                }
            }
        }
    }
    state.seen = Some(current.clone());
}

/// `session` waits for a reload once idle: the admin's (`force`) or a plain one.
/// A plain reload not yet out becomes the admin's.
fn queue(state: &mut Reloader, session: &Session, force: bool, from: Option<&str>) {
    let entry = state
        .pending
        .entry(session.process_key.clone())
        .or_insert(Pending {
            force,
            from: None,
            id: session.id.clone(),
            conversation_key: session.conversation_key.clone(),
            provider: session.provider.clone(),
            pid: session.pid,
            start: session.start.clone(),
            dispatched: None,
            idle_since: None,
            refusals: 0,
        });
    if force && entry.dispatched.is_none() {
        entry.force = true;
        entry.from = from.map(str::to_owned);
    }
}

/// The sessions waiting for the admin's reload, for listings to follow.
fn forced(state: &Reloader) -> BTreeSet<String> {
    state
        .pending
        .iter()
        .filter(|(_, pending)| pending.force)
        .map(|(key, _)| key.clone())
        .collect()
}

/// A reload that cannot reach `key`: it is dropped and, if it was the
/// admin's and the session has neither reloaded for these servers nor been
/// told before, its chat is told once to restart. Returns whether a note
/// was added.
fn give_up(state: &mut Reloader, key: &str, mcp: &str) -> bool {
    let Some(pending) = state.pending.remove(key) else {
        return false;
    };
    if !pending.force
        || state.loaded.get(key).map(String::as_str) == Some(mcp)
        || !state.told.insert(key.to_owned())
    {
        return false;
    }
    let from = pending.from.unwrap_or_else(|| "the admin".into());
    note(
        state,
        &pending.conversation_key,
        &format!("Restart this conversation to use the new tools from {from}"),
    );
    true
}

fn stale(state: &Reloader, session: &Session, current: &Digests, since: i64) -> bool {
    current.mcp != EMPTY
        && session.started_ms < since
        && state.loaded.get(&session.process_key) != Some(&current.mcp)
}

fn note(state: &mut Reloader, conversation_key: &str, text: &str) {
    state.next_note += 1;
    let id = state.next_note;
    state
        .notes
        .push_back((id, conversation_key.to_owned(), text.to_owned()));
    while state.notes.len() > NOTES {
        state.notes.pop_front();
    }
}

/// `reload_sessions` (the admin's link), `shared_reload` (the host, in a
/// machine), or the admin's reload of their own container projects: each
/// session that predates the shared servers reloads once idle. A host asks
/// its machines too, says which it could not reach, and follows their notes.
pub(crate) fn request(from: Option<&str>) -> Result<Value> {
    let mut sessions = Vec::new();
    let mut unreachable: Vec<String> = Vec::new();
    if let Some(dir) = local_dir()
        && let Some((current, modified)) = digests(&dir)
    {
        let live = sessions_now()?;
        let mut state = reloader().lock().unwrap();
        sessions = ask(&mut state, &current, modified, &live, from, |session| {
            helper(&session.provider, session.pid, &session.start).is_some()
        });
    }
    if std::env::var_os(crate::people::machines::INSIDE_ENV).is_none()
        && let Some(links) = crate::people::machines::link::links()
    {
        reloader().lock().unwrap().follow_until = Some(Instant::now() + FOLLOW);
        for link in links.all() {
            let name = link.machine.name.clone();
            match link.call(
                "shared_reload",
                json!({"force": true, "from": from}),
                Duration::from_secs(20),
            ) {
                Ok(mut said) => {
                    crate::people::machines::route::wrap(&name, &mut said);
                    sessions.extend(said["sessions"].as_array().cloned().unwrap_or_default());
                }
                Err(error) => {
                    eprintln!("Reloading {name}'s sessions: {error:#}");
                    unreachable.push(name);
                }
            }
        }
    }
    Ok(json!({"sessions": sessions, "unreachable": unreachable}))
}

/// The admin's request against the shared folder as it is now: each session
/// that predates its servers waits to reload once idle, and one with no Mod
/// connection (`has_mod`) is told to restart. Finding none, the request holds
/// for [`ARM`]: the delivery it was made for may not be here yet.
fn ask(
    state: &mut Reloader,
    current: &Digests,
    modified: i64,
    live: &[Session],
    from: Option<&str>,
    has_mod: impl Fn(&Session) -> bool,
) -> Vec<Value> {
    observe(state, current, modified, live);
    let since = state.mcp_since_ms;
    let mut sessions = Vec::new();
    for session in live {
        if !stale(state, session, current, since) {
            continue;
        }
        queue(state, session, true, from);
        // No Mod connection: told to restart now, not when idle.
        if !has_mod(session) {
            give_up(state, &session.process_key, &current.mcp);
            sessions.push(json!({"conversation_key": session.conversation_key,
                "state": "restart"}));
            continue;
        }
        sessions.push(json!({"conversation_key": session.conversation_key,
            "state": if session.idle { "reloading" } else { "pending" }}));
    }
    state.armed = sessions
        .is_empty()
        .then(|| (Instant::now() + ARM, from.map(str::to_owned)));
    sessions
}

fn sessions_now() -> Result<Vec<Session>> {
    sessions(&client()?)
}

/// Counts for the admin's People row: sessions that predate the shared
/// servers, and reloads waiting for idle, machines included.
pub(crate) fn status() -> Value {
    let state = reloader().lock().unwrap();
    let pending = state.pending.values().filter(|p| p.force).count() as u64;
    let (mut stale, mut waiting) = (state.stale as u64, pending);
    for (machine_stale, machine_pending) in state.machine_counts.values() {
        stale += machine_stale;
        waiting += machine_pending;
    }
    json!({"stale": stale, "pending": waiting})
}

/// A machine's notes after `after`, for its host to hand on.
pub(crate) fn notes_after(after: u64) -> Value {
    let state = reloader().lock().unwrap();
    let notes: Vec<Value> = state
        .notes
        .iter()
        .filter(|(id, _, _)| *id > after)
        .map(|(id, key, text)| json!({"id": id, "conversation_key": key, "text": text}))
        .collect();
    drop(state);
    let mut value = status();
    value["notes"] = json!(notes);
    value
}

/// `agent_notes`: one-line notes for agents' chats, newest last.
pub(crate) fn notes() -> Value {
    let state = reloader().lock().unwrap();
    json!({"notes": state.notes.iter().map(|(id, key, text)| json!({
        "id": id, "conversation_key": key, "text": text,
    })).collect::<Vec<_>>()})
}

/// Whether a session waits to reload once idle.
pub(crate) fn pending(process_key: &str) -> bool {
    reloader()
        .lock()
        .unwrap()
        .pending
        .get(process_key)
        .is_some_and(|pending| pending.force)
}

/// On a person's host: each machine's notes, wrapped as the host names its
/// agents, while a request is recent.
fn follow_machines() -> bool {
    if std::env::var_os(crate::people::machines::INSIDE_ENV).is_some() {
        return false;
    }
    let follow = reloader()
        .lock()
        .unwrap()
        .follow_until
        .is_some_and(|until| Instant::now() < until);
    let Some(links) = crate::people::machines::link::links().filter(|_| follow) else {
        return false;
    };
    let mut changed = false;
    for link in links.all() {
        let name = link.machine.name.clone();
        let after = reloader()
            .lock()
            .unwrap()
            .machines
            .get(&name)
            .copied()
            .unwrap_or(0);
        let Ok(mut said) = link.call(
            "shared_reload_status",
            json!({"after": after}),
            Duration::from_secs(5),
        ) else {
            continue;
        };
        crate::people::machines::route::wrap(&name, &mut said);
        let mut state = reloader().lock().unwrap();
        state.machine_counts.insert(
            name.clone(),
            (
                said["stale"].as_u64().unwrap_or(0),
                said["pending"].as_u64().unwrap_or(0),
            ),
        );
        for item in said["notes"].as_array().into_iter().flatten() {
            let (Some(id), Some(key), Some(text)) = (
                item["id"].as_u64(),
                item["conversation_key"].as_str(),
                item["text"].as_str(),
            ) else {
                continue;
            };
            if id > after {
                state.machines.insert(name.clone(), id);
                note(&mut state, key, text);
                changed = true;
            }
        }
    }
    changed
}

/// What this person has of their own among `names`: theirs win over the
/// admin's of the same name. Read from their Claude's skills folders and its
/// user-scope servers; only the names asked about are said.
pub(crate) fn clashes(names: &Value) -> Value {
    // A person's own Claude lives only in their machines; the host's Claude
    // folders are the admin's, whose names are never a person's own.
    if crate::people::person::is_person() {
        return json!({"skills": [], "mcp": []});
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".claude")));
    let mut skills = BTreeSet::new();
    for folder in [
        config.as_ref().map(|config| config.join("skills")),
        home.as_ref().map(|home| home.join(".agents/skills")),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(entries) = std::fs::read_dir(folder) {
            skills.extend(entries.flatten().filter_map(|entry| {
                entry
                    .path()
                    .join("SKILL.md")
                    .is_file()
                    .then(|| entry.file_name().to_string_lossy().into_owned())
            }));
        }
    }
    let json_path = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir).join(".claude.json"),
        None => home
            .as_ref()
            .map(|home| home.join(".claude.json"))
            .unwrap_or_default(),
    };
    let servers: BTreeSet<String> = std::fs::read(json_path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|config| config["mcpServers"].as_object().cloned())
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    let asked = |key: &str, have: &BTreeSet<String>| -> Vec<String> {
        names[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| have.contains(*name))
            .map(str::to_owned)
            .collect()
    };
    json!({"skills": asked("skills", &skills), "mcp": asked("mcp", &servers)})
}

/// On a person's host: each of their machines' own names among `names`,
/// asked of all at once within a few seconds; a machine that does not answer
/// in time is left out this time.
pub(crate) fn machine_clashes(names: &Value) -> Value {
    let Some(links) = crate::people::machines::link::links() else {
        return json!({});
    };
    let answers: Vec<(String, Option<Value>)> = std::thread::scope(|scope| {
        let asked: Vec<_> = links
            .all()
            .into_iter()
            .map(|link| {
                scope.spawn(move || {
                    let said = link
                        .call(
                            "shared_reload_status",
                            json!({"after": u64::MAX, "names": names}),
                            Duration::from_secs(3),
                        )
                        .ok()
                        .map(|said| said["clashes"].clone())
                        .filter(|clashes| clashes.is_object());
                    (link.machine.name.clone(), said)
                })
            })
            .collect();
        asked
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    });
    let mut machines = serde_json::Map::new();
    for (name, clashes) in answers {
        if let Some(clashes) = clashes {
            machines.insert(name, clashes);
        }
    }
    Value::Object(machines)
}

fn clash_set(value: &Value) -> crate::claude_proxy::shared_tools::Set {
    crate::claude_proxy::shared_tools::Set {
        skills: names(&value["skills"]),
        mcp: names(&value["mcp"]),
    }
}

/// What this person is given, for their Connections: each shared skill and
/// server by name, read from their shared folder.
pub(crate) fn provider(admin: &str) -> Option<Value> {
    let dir = local_dir().or_else(person_shared)?;
    let plugin = dir.join("plugin");
    if !plugin.is_dir() {
        return None;
    }
    let mut items = Vec::new();
    let mcp: Value = std::fs::read(plugin.join(".mcp.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    for name in mcp["mcpServers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| name)
    {
        items.push(
            json!({"id": format!("mcp:{name}"), "title": name, "subtitle": "MCP server",
            "status": "shared", "detail": format!("Runs as {admin}"), "actions": []}),
        );
    }
    let mut skills: Vec<_> = std::fs::read_dir(plugin.join("skills"))
        .map(|entries| entries.flatten().collect())
        .unwrap_or_default();
    skills.sort_by_key(|entry| entry.file_name());
    for entry in skills {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let description = std::fs::read_to_string(entry.path().join("SKILL.md"))
            .map(|text| skill_description(&text))
            .unwrap_or_default();
        items.push(
            json!({"id": format!("skill:{name}"), "title": name, "subtitle": "Skill",
            "status": "shared", "detail": description, "actions": []}),
        );
    }
    let stale = reloader().lock().unwrap().stale;
    let mut detail = if items.is_empty() {
        format!("Nothing from {admin} yet")
    } else {
        format!("{} from {admin}", items.len())
    };
    if stale > 0 {
        detail.push_str(&format!(
            " · {stale} running conversation{} get new tools when restarted or reloaded",
            if stale == 1 { "" } else { "s" }
        ));
    }
    Some(json!({
        "id": crate::claude_proxy::shared_tools::PROVIDER,
        "name": format!("Shared by {admin}"),
        "description": "Skills and MCP servers your agents can use",
        "icon": {"symbol": "box"},
        "origin": "admin",
        "state": {"status": if items.is_empty() { "off" } else { "shared" }, "detail": detail},
        "actions": [],
        "offers": [],
        "items": items,
    }))
}

/// A SKILL.md's `description`, on one line, cut short.
fn skill_description(text: &str) -> String {
    let Some(front) = text
        .strip_prefix("---")
        .and_then(|rest| rest.split_once("\n---"))
        .map(|(front, _)| front)
    else {
        return String::new();
    };
    let line = front
        .lines()
        .find_map(|line| line.strip_prefix("description:"))
        .unwrap_or("")
        .trim()
        .trim_matches(['"', '\'']);
    line.chars().take(300).collect()
}

/// The admin's view, refreshed every 15 s (`VENDETTA_TEST_SHARED_STATUS_MS` in a
/// test): each linked person's counts and clashes, which leave clashing items
/// out of their targets.
pub(crate) fn start_admin(publish: Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>) {
    let _ = std::thread::Builder::new()
        .name("shared-status".into())
        .spawn(move || {
            loop {
                std::thread::sleep(crate::worker::timer(
                    "SHARED_STATUS",
                    Duration::from_secs(15),
                ));
                let (mut people, mut targets) = (false, false);
                // Items the admin deleted lose their picks.
                match crate::claude_proxy::shared_tools::prune() {
                    Ok(pruned) => (people, targets) = (pruned, pruned),
                    Err(error) => eprintln!("Shared tools: unpicking deleted items: {error:#}"),
                }
                if let Some(peers) = crate::people::peers::peers() {
                    for person in peers.directory().people {
                        let Some(link) = peers.links.get(&person.name) else {
                            continue;
                        };
                        if link.state() != crate::people::peers::link::State::Linked {
                            continue;
                        }
                        let picked = crate::claude_proxy::shared_tools::requested_for(&person.name);
                        let Ok(said) = link.call(
                            &peers,
                            "shared_status",
                            json!({"names": picked}),
                            Duration::from_secs(10),
                        ) else {
                            continue;
                        };
                        targets |= crate::claude_proxy::shared_tools::set_clashes(
                            &person.name,
                            clash_set(&said["clashes"]),
                        );
                        for (machine, clashes) in said["machines"].as_object().into_iter().flatten()
                        {
                            targets |= crate::claude_proxy::shared_tools::set_clashes(
                                &crate::claude_proxy::shared_tools::machine_key(
                                    &person.name,
                                    machine,
                                ),
                                clash_set(clashes),
                            );
                        }
                        people |= crate::claude_proxy::shared_tools::set_status(
                            &person.name,
                            json!({"stale": said["stale"], "pending": said["pending"]}),
                        );
                    }
                }
                if let Some(links) = crate::people::machines::link::links() {
                    let (mut stale, mut pending) = (0, 0);
                    let picked = crate::claude_proxy::shared_tools::requested_for(
                        crate::claude_proxy::shared_tools::MACHINES,
                    );
                    for link in links.all() {
                        if let Ok(said) = link.call(
                            "shared_reload_status",
                            json!({"after": u64::MAX, "names": picked}),
                            Duration::from_secs(5),
                        ) {
                            stale += said["stale"].as_u64().unwrap_or(0);
                            pending += said["pending"].as_u64().unwrap_or(0);
                            targets |= crate::claude_proxy::shared_tools::set_clashes(
                                &crate::claude_proxy::shared_tools::machine_key(
                                    crate::claude_proxy::shared_tools::MACHINES,
                                    &link.machine.name,
                                ),
                                clash_set(&said["clashes"]),
                            );
                        }
                    }
                    people |= crate::claude_proxy::shared_tools::set_status(
                        crate::claude_proxy::shared_tools::MACHINES,
                        json!({"stale": stale, "pending": pending}),
                    );
                }
                if people {
                    publish(&vendetta_protocol::Event::People);
                }
                if targets {
                    publish(&vendetta_protocol::Event::ProxyTargets);
                }
            }
        });
}

fn names(value: &Value) -> BTreeSet<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_predates_the_shared_servers_until_it_reloads() {
        let session = Session {
            id: "a".into(),
            provider: "bridged".into(),
            process_key: "p".into(),
            conversation_key: "c".into(),
            pid: 1,
            start: "1".into(),
            started_ms: 1_000,
            idle: true,
        };
        let mut state = Reloader::default();
        let current = Digests {
            skills: EMPTY.into(),
            mcp: "abc".into(),
        };
        assert!(stale(&state, &session, &current, 2_000));
        assert!(
            !stale(&state, &session, &current, 500),
            "started after the change"
        );
        state.loaded.insert("p".into(), "abc".into());
        assert!(!stale(&state, &session, &current, 2_000));
        let nothing = Digests {
            skills: "x".into(),
            mcp: EMPTY.into(),
        };
        assert!(!stale(&Reloader::default(), &session, &nothing, 2_000));
    }

    fn shopping() -> Session {
        Session {
            id: "a".into(),
            provider: "bridged".into(),
            process_key: "p".into(),
            conversation_key: "c".into(),
            pid: 1,
            start: "1".into(),
            // 19:07, before the share at 19:38.
            started_ms: 1_907,
            idle: true,
        }
    }

    fn shared(mcp: &str) -> Digests {
        Digests {
            skills: EMPTY.into(),
            mcp: mcp.into(),
        }
    }

    #[test]
    fn a_request_before_the_pass_sees_the_new_server_still_reloads_what_predates_it() {
        let live = [shopping()];
        let mut state = Reloader::default();
        // The machine's worker started at 18:00 and its pass saw what was shared then.
        observe(&mut state, &shared(EMPTY), 1_800, &live);
        // At 19:38 the server is delivered, and the admin's request comes
        // before the next pass.
        let said = ask(
            &mut state,
            &shared("ebag"),
            1_938,
            &live,
            Some("Georgi"),
            |_| true,
        );
        assert_eq!(
            said,
            vec![json!({"conversation_key": "c", "state": "reloading"})]
        );
        let pending = &state.pending["p"];
        assert!(pending.force && pending.from.as_deref() == Some("Georgi"));
        assert!(state.armed.is_none(), "it found its sessions");
        // The pass after it sees nothing new and keeps the reload.
        observe(&mut state, &shared("ebag"), 1_938, &live);
        assert!(state.pending["p"].force);
    }

    #[test]
    fn a_request_before_the_delivery_takes_the_server_that_comes_soon_after() {
        let live = [shopping()];
        let mut state = Reloader::default();
        observe(&mut state, &shared(EMPTY), 1_800, &live);
        let said = ask(
            &mut state,
            &shared(EMPTY),
            1_800,
            &live,
            Some("Georgi"),
            |_| true,
        );
        assert!(said.is_empty() && state.pending.is_empty());
        // Delivered after the request: the pass takes it as the admin's.
        observe(&mut state, &shared("ebag"), 1_938, &live);
        let pending = &state.pending["p"];
        assert!(pending.force && pending.from.as_deref() == Some("Georgi"));
        // Once: a later change is not the admin's request.
        state.pending.clear();
        observe(&mut state, &shared("other"), 1_950, &live);
        assert!(state.pending.is_empty(), "reloaded again on its own");
    }

    #[test]
    fn a_request_that_found_nothing_holds_only_a_while() {
        let live = [shopping()];
        let mut state = Reloader::default();
        observe(&mut state, &shared(EMPTY), 1_800, &live);
        ask(&mut state, &shared(EMPTY), 1_800, &live, None, |_| true);
        state.armed.as_mut().unwrap().0 = Instant::now() - Duration::from_secs(1);
        observe(&mut state, &shared("ebag"), 1_938, &live);
        assert!(state.pending.is_empty(), "a stale request reloaded");
    }

    fn waiting(force: bool) -> Pending {
        Pending {
            force,
            from: Some("Georgi".into()),
            id: "a".into(),
            conversation_key: "c".into(),
            provider: "bridged".into(),
            pid: 1,
            start: "1".into(),
            dispatched: None,
            idle_since: None,
            refusals: 0,
        }
    }

    #[test]
    fn a_reload_that_cannot_reach_a_session_tells_its_chat_to_restart_once() {
        let mut state = Reloader::default();
        state.pending.insert("p".into(), waiting(true));
        assert!(give_up(&mut state, "p", "abc"));
        assert!(state.pending.is_empty());
        let texts: Vec<_> = state
            .notes
            .iter()
            .map(|(_, key, text)| (key, text))
            .collect();
        assert_eq!(
            texts,
            [(
                &"c".to_owned(),
                &"Restart this conversation to use the new tools from Georgi".to_owned()
            )]
        );
        // Asked again and failing again: never a second note.
        state.pending.insert("p".into(), waiting(true));
        assert!(!give_up(&mut state, "p", "abc"));
        assert_eq!(state.notes.len(), 1);
        // A skills reload is not the admin's request: nothing to say.
        state.pending.insert("q".into(), waiting(false));
        assert!(!give_up(&mut state, "q", "abc"));
        // A session that already reloaded for these servers is never told.
        state.loaded.insert("r".into(), "abc".into());
        state.pending.insert("r".into(), waiting(true));
        assert!(!give_up(&mut state, "r", "abc"));
        assert_eq!(state.notes.len(), 1);
    }

    #[test]
    fn the_empty_digest_is_that_of_nothing() {
        use sha2::{Digest, Sha256};
        let digest: String = Sha256::digest(b"")
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(&digest[..16], EMPTY);
    }

    #[test]
    fn descriptions_come_from_front_matter() {
        assert_eq!(
            skill_description("---\nname: a\ndescription: \"Does a\"\n---\n"),
            "Does a"
        );
    }
}
